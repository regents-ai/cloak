use std::fs::{self, OpenOptions}; use std::io::{self, Read, Write}; use std::path::{Component, Path, PathBuf}; use std::process::Command;
#[cfg(not(windows))] use chacha20poly1305::aead::{Aead, KeyInit, OsRng, Payload};
#[cfg(not(windows))] use chacha20poly1305::{ChaCha20Poly1305, Nonce}; use chrono::Utc;
#[cfg(not(windows))] use pbkdf2::pbkdf2_hmac;
#[cfg(not(windows))] use rand::RngCore; use serde::{Deserialize, Serialize, de::DeserializeOwned};
#[cfg(not(windows))] use sha2::Sha512; use thiserror::Error; use uuid::Uuid;
#[cfg(not(windows))] use zeroize::Zeroize;
use zeroize::Zeroizing;
#[cfg(windows)]
use windows_sys::Win32::Storage::FileSystem as win;
fn canonical_path_best_effort(path: &Path) -> PathBuf {
    fs::canonicalize(path).unwrap_or_else(|_| {
        path.parent()
            .and_then(|p| fs::canonicalize(p).ok())
            .and_then(|p| path.file_name().map(|n| p.join(n)))
            .unwrap_or_else(|| path.to_path_buf())
    })
}

/// Process-wide cache of shared instances keyed by canonicalized path (handles non-existent leaf paths via parent canonicalization).
pub struct PathKeyedCache<T>(std::sync::OnceLock<std::sync::Mutex<std::collections::HashMap<PathBuf, std::sync::Arc<T>>>>);
impl<T> PathKeyedCache<T> {
    pub const fn new() -> Self { Self(std::sync::OnceLock::new()) }
    pub fn get_or_init(&self, path: &Path, init: impl FnOnce() -> T) -> std::sync::Arc<T> {
        let key = canonical_path_best_effort(path);
        let mut g = self.0.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new())).lock().unwrap_or_else(|e| e.into_inner());
        std::sync::Arc::clone(g.entry(key).or_insert_with(|| std::sync::Arc::new(init())))
    }
}
impl<T> Default for PathKeyedCache<T> { fn default() -> Self { Self::new() } }

/// Reads and JSON-deserializes an optional file, returning `None` on missing or unreadable data.
pub(crate) fn read_json_opt<T: DeserializeOwned>(path: &Path) -> Option<T> {
    fs::read(path).ok().and_then(|b| serde_json::from_slice(&b).ok())
}

/// Serializes `val` as pretty JSON and writes it atomically with owner-only permissions.
pub(crate) fn write_json_pretty_atomically<T: Serialize + ?Sized>(
    path: &Path,
    val: &T,
) -> io::Result<()> {
    let bytes = serde_json::to_vec_pretty(val)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    write_owner_only_atomically(path, &bytes)
}

/// Rejects `..` traversal and symlinks on `path` and every existing component
/// (allowing only macOS's standard `/var -> private/var` and `/tmp -> private/tmp` system links).
pub fn reject_symlink_path(path: &Path) -> io::Result<()> {
    if path.as_os_str().is_empty() {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "empty path"));
    }
    let mut acc = PathBuf::new();
    for comp in path.components() {
        if matches!(comp, Component::ParentDir) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!("refusing parent traversal in path: {}", path.display()),
            ));
        }
        acc.push(comp.as_os_str());
        if !matches!(comp, Component::Normal(_)) {
            continue;
        }
        match fs::symlink_metadata(&acc) {
            Ok(meta) if meta.file_type().is_symlink() => {
                #[cfg(target_os = "macos")]
                if matches!(acc.to_str(), Some("/var") | Some("/tmp"))
                    && fs::read_link(&acc)
                        .ok()
                        .as_deref()
                        .and_then(Path::to_str)
                        .is_some_and(|t| t == "private/var" || t == "private/tmp")
                {
                    continue;
                }
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    format!("refusing symlink path: {}", acc.display()),
                ));
            }
            Ok(_) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

pub enum FileAccess {
    Read,
    WriteForRemoval,
    Lock,
}

/// Opens a single-link regular file without truncating it. Only lock files may be created.
/// The open flags protect the final component, not ancestors. Use trusted directories.
pub fn open_verified_regular_file(
    path: &Path,
    access: FileAccess,
    label: &str,
) -> io::Result<Option<fs::File>> {
    reject_symlink_path(path)?;
    // Avoid opening known devices or pipes. The handle checks below are authoritative.
    match fs::symlink_metadata(path) {
        Ok(meta) if !meta.is_file() => {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, format!("{label} is not a regular file")));
        }
        Ok(_) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    let mut opts = OpenOptions::new();
    match access {
        FileAccess::Read => opts.read(true),
        FileAccess::WriteForRemoval => opts.read(cfg!(unix)).write(true),
        FileAccess::Lock => opts.read(true).write(true).create(true).truncate(false),
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        opts.custom_flags(win::FILE_FLAG_OPEN_REPARSE_POINT);
        if matches!(access, FileAccess::WriteForRemoval) {
            opts.access_mode(win::FILE_GENERIC_WRITE | win::FILE_READ_ATTRIBUTES | win::DELETE).share_mode(0);
        } else if matches!(access, FileAccess::Lock) {
            opts.share_mode(win::FILE_SHARE_READ | win::FILE_SHARE_WRITE);
        }
    }
    let file = match opts.open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    let meta = file.metadata()?;
    if !meta.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("{label} is not a regular file"),
        ));
    }
    #[cfg(unix)]
    let single_link = std::os::unix::fs::MetadataExt::nlink(&meta) == 1;
    #[cfg(windows)]
    let single_link = {
        use std::os::windows::io::AsRawHandle;
        let mut info = std::mem::MaybeUninit::<win::BY_HANDLE_FILE_INFORMATION>::uninit();
        // SAFETY: the file stays open and the API initializes the output on success.
        if unsafe { win::GetFileInformationByHandle(file.as_raw_handle(), info.as_mut_ptr()) } == 0 {
            return Err(io::Error::last_os_error());
        }
        let info = unsafe { info.assume_init() };
        if info.dwFileAttributes & win::FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(io::Error::new(io::ErrorKind::PermissionDenied, format!("{label} is redirected")));
        }
        info.nNumberOfLinks == 1
    };
    if !single_link {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, format!("{label} must have exactly one file link")));
    }
    Ok(Some(file))
}

/// Removes only the file opened with `WriteForRemoval`, keeping its handle live through unlink.
pub fn remove_verified_file(path: &Path, file: fs::File) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let opened = file.metadata()?;
        let current = fs::symlink_metadata(path)?;
        if current.nlink() != 1 || (current.dev(), current.ino()) != (opened.dev(), opened.ino()) {
            return Err(io::Error::new(io::ErrorKind::PermissionDenied, "file changed before removal"));
        }
        fs::remove_file(path)
    }
    #[cfg(windows)]
    {
        use std::os::windows::io::AsRawHandle;
        // Delete by the exclusive handle, without resolving the path again.
        let _ = path;
        let disposition = win::FILE_DISPOSITION_INFO { DeleteFile: 1 };
        // SAFETY: both the file handle and the disposition remain valid for the call.
        let ok = unsafe {
            win::SetFileInformationByHandle(
                file.as_raw_handle(),
                win::FileDispositionInfo,
                std::ptr::from_ref(&disposition).cast(),
                size_of::<win::FILE_DISPOSITION_INFO>() as u32,
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
}

/// Opens an existing verified file and returns metadata from that handle.
pub fn open_regular_file_no_follow(
    path: &Path,
    label: &str,
) -> io::Result<Option<(fs::File, fs::Metadata)>> {
    let Some(file) = open_verified_regular_file(path, FileAccess::Read, label)? else {
        return Ok(None);
    };
    let meta = file.metadata()?;
    Ok(Some((file, meta)))
}

/// Opens a regular file without following symlinks (`O_NOFOLLOW | O_NONBLOCK` on Unix)
/// and reads at most `max_bytes`, returning `Ok(None)` when absent.
pub fn read_bounded_regular_file_if_present(
    path: &Path,
    max_bytes: u64,
    label: &str,
) -> io::Result<Option<Vec<u8>>> {
    let Some((file, meta)) = open_regular_file_no_follow(path, label)? else {
        return Ok(None);
    };
    if meta.len() > max_bytes {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("{label} exceeds {max_bytes}-byte safety limit cap ({} bytes)", meta.len()),
        ));
    }
    let mut bytes = Vec::with_capacity(meta.len().min(max_bytes) as usize);
    file.take(max_bytes.saturating_add(1)).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > max_bytes {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("{label} exceeded {max_bytes}-byte safety limit cap during read"),
        ));
    }
    Ok(Some(bytes))
}

const TAIL_READ_INITIAL_WINDOW_BYTES: u64 = 64 * 1024;

/// Iterates byte lines in reverse order matching `str::lines().rev()` (handles `\n` and `\r\n`,
/// ignores a single trailing newline, and preserves bare `\r`).
fn rev_byte_lines(bytes: &[u8]) -> impl Iterator<Item = &[u8]> {
    bytes.split_inclusive(|&b| b == b'\n').rev().map(|line| {
        if let Some(without_lf) = line.strip_suffix(b"\n") {
            without_lf.strip_suffix(b"\r").unwrap_or(without_lf)
        } else {
            line
        }
    })
}

/// Reads from the end of `path` using a UTF-8/CRLF-safe adaptive byte window (`64 KiB`, growing
/// `4x` per retry up to byte 0). Invokes `extract(rev_lines, reached_start)` on complete tail
/// lines in reverse order, stopping once `extract` returns `Some(value)` or `reached_start` is
/// true. Returns `Ok(None)` when `path` does not exist or is empty.
pub(crate) fn read_tail_lines_adaptive<T>(
    path: &Path,
    mut extract: impl for<'a> FnMut(&mut (dyn Iterator<Item = &'a [u8]> + 'a), bool) -> Option<T>,
) -> io::Result<Option<T>> {
    use std::io::{Seek, SeekFrom};

    let mut file = match fs::File::open(path) {
        Ok(file) => file,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(err),
    };
    let file_len = file.metadata()?.len();
    if file_len == 0 {
        return Ok(None);
    }
    let mut window = TAIL_READ_INITIAL_WINDOW_BYTES;
    let mut buf = Vec::new();
    loop {
        let start = file_len.saturating_sub(window);
        let to_read = file_len - start;
        let capacity = usize::try_from(to_read).map_err(|_| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "tail read window exceeds addressable memory",
            )
        })?;
        file.seek(SeekFrom::Start(start))?;
        buf.clear();
        buf.reserve_exact(capacity);
        Read::by_ref(&mut file).take(to_read).read_to_end(&mut buf)?;
        let reached_start = start == 0;
        let slice = if reached_start {
            buf.as_slice()
        } else if let Some(pos) = buf.iter().position(|&b| b == b'\n') {
            &buf[pos + 1..]
        } else {
            window = window.saturating_mul(4);
            continue;
        };
        let mut lines = rev_byte_lines(slice);
        if let Some(out) = extract(&mut lines, reached_start) {
            return Ok(Some(out));
        }
        if reached_start {
            return Ok(None);
        }
        window = window.saturating_mul(4);
    }
}

/// Atomically creates a brand-new owner-only file (`O_CREAT | O_EXCL | O_NOFOLLOW`, `0o600` on Unix).
pub fn create_new_owner_only_file(path: &Path) -> io::Result<fs::File> {
    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    opts.open(path)
}

/// A user-selected backup must never replace an existing file or change directory permissions.
pub fn save_new_encrypted_backup(path: &Path, bytes: &[u8]) -> io::Result<Vec<u8>> {
    reject_symlink_path(path)?;
    let parent = parent_or_dot(path);
    let mut file = tempfile::NamedTempFile::new_in(parent)?;
    set_owner_only_file_permissions(file.path())?;
    file.write_all(bytes)?;
    file.as_file().sync_all()?;
    // Make the finished copy visible only after the encrypted data reaches disk.
    file.persist_noclobber(path).map_err(|err| match err.error.kind() {
        io::ErrorKind::AlreadyExists => io::Error::new(err.error.kind(), "Choose a new filename to keep your earlier backup."),
        _ => err.error,
    })?;
    #[cfg(unix)]
    fs::File::open(parent)?.sync_all()?;
    read_bounded_regular_file_if_present(path, bytes.len() as u64, "wallet backup")?
        .filter(|saved| saved == bytes)
        .ok_or_else(|| io::Error::other("Could not verify the saved backup. Choose another location."))
}

/// Removes `path` if it exists, treating `NotFound` as success.
pub(crate) fn remove_file_if_exists(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

/// Resolves an optional JSON param override when explicitly permitted by host policy; otherwise uses `default`.
pub(crate) fn resolve_param_override<T: DeserializeOwned>(
    allow: bool,
    params: &serde_json::Value,
    key: &str,
    default: T,
) -> T {
    if allow {
        params.get(key).and_then(|v| serde_json::from_value(v.clone()).ok()).unwrap_or(default)
    } else {
        default
    }
}

pub(crate) const MAX_SYNCED_JSON_BYTES: u64 = 16 * 1024 * 1024;

fn load_synced_json<T: DeserializeOwned + Default>(
    path: &Path,
    label: &str,
    quarantine_stem: &str,
) -> (T, Option<String>, Option<PathBuf>) {
    match read_bounded_regular_file_if_present(path, MAX_SYNCED_JSON_BYTES, label) {
        Ok(Some(bytes)) => match serde_json::from_slice(&bytes) {
            Ok(val) => (val, None, None),
            Err(e) => {
                let q = quarantine_corrupt_file(path, &bytes, quarantine_stem);
                let note = q.as_ref().map(|p| format!(" (quarantined to {})", p.display())).unwrap_or_default();
                (T::default(), Some(format!("unparseable {label} JSON: {e}{note}")), q)
            }
        },
        Ok(None) => (T::default(), None, None),
        Err(e) => (T::default(), Some(format!("unreadable {label} file ({}): {e}", path.display())), None),
    }
}

/// Stamp-synced, file-locked, fail-closed JSON store with corrupt-file quarantine.
pub(crate) struct SyncedJsonStore<T> {
    pub(crate) path: PathBuf,
    label: &'static str,
    quarantine_stem: &'static str,
    pub(crate) data: T,
    stamp: Option<(std::time::SystemTime, u64)>,
    pub(crate) corrupt_error: Option<String>,
    quarantined_path: Option<PathBuf>,
}

impl<T: Serialize + DeserializeOwned + Default + Clone> SyncedJsonStore<T> {
    pub(crate) fn open(path: PathBuf, label: &'static str, quarantine_stem: &'static str) -> Self {
        let stamp = file_stamp(&path);
        let (data, corrupt_error, quarantined_path) = load_synced_json(&path, label, quarantine_stem);
        Self { path, label, quarantine_stem, data, stamp, corrupt_error, quarantined_path }
    }
    pub(crate) fn is_corrupted(&self) -> bool { self.corrupt_error.is_some() }
    pub(crate) fn corrupt_reason(&self) -> Option<&str> { self.corrupt_error.as_deref() }
    pub(crate) fn quarantined_path(&self) -> Option<&Path> { self.quarantined_path.as_deref() }
    pub(crate) fn corrupt_msg(&self, store_name: &str) -> Option<String> {
        self.corrupt_error.as_ref().map(|e| format!("{store_name} is corrupted ({e}); stopped to protect your saved data."))
    }
    pub(crate) fn sync(&mut self) {
        let cur = file_stamp(&self.path);
        if cur != self.stamp { self.reload(cur); }
    }
    fn reload(&mut self, stamp: Option<(std::time::SystemTime, u64)>) {
        let (data, corrupt, q) = load_synced_json(&self.path, self.label, self.quarantine_stem);
        self.data = data;
        self.corrupt_error = corrupt;
        if q.is_some() { self.quarantined_path = q; }
        self.stamp = stamp;
    }
    pub(crate) fn snapshot(&self) -> (T, Option<String>) {
        if file_stamp(&self.path) != self.stamp {
            let (data, corrupt, _) = load_synced_json(&self.path, self.label, self.quarantine_stem);
            (data, corrupt)
        } else {
            (self.data.clone(), self.corrupt_error.clone())
        }
    }
    pub(crate) fn fresh(&self) -> T { self.snapshot().0 }
    fn save_io(&mut self) -> io::Result<()> {
        write_json_pretty_atomically(&self.path, &self.data)?;
        self.stamp = file_stamp(&self.path);
        Ok(())
    }
    pub(crate) fn save_checked(&mut self, store_name: &str, enforce_corrupt: bool) -> Result<(), String> {
        if enforce_corrupt && let Some(msg) = self.corrupt_msg(store_name) {
            return Err(msg);
        }
        self.save_io().map_err(|e| format!("write {}: {e}", self.path.display()))
    }
    pub(crate) fn mutate_locked<R, E: From<io::Error>>(
        &mut self,
        on_corrupt: impl FnOnce(String) -> E,
        f: impl FnOnce(&mut T) -> Result<R, E>,
    ) -> Result<R, E> {
        let path = self.path.clone();
        with_file_lock::<R, E>(&path, || {
            // Equal-size writes can share the same timestamp. Only the locked bytes can reserve an ID.
            self.reload(file_stamp(&path));
            if let Some(ref reason) = self.corrupt_error {
                return Err(on_corrupt(reason.clone()));
            }
            let out = f(&mut self.data)?;
            self.save_io()?;
            Ok(out)
        })
    }
    pub(crate) fn restore_locked<E: From<io::Error> + From<serde_json::Error>>(
        &mut self,
        bytes: &[u8],
    ) -> Result<(), E> {
        let parsed: T = serde_json::from_slice(bytes)?;
        let path = self.path.clone();
        with_file_lock::<(), E>(&path, || {
            self.corrupt_error = None;
            self.data = parsed;
            self.save_io()?;
            Ok(())
        })
    }
}

/// Bounded newest-first persisted receipt history (owner-only atomic JSON).
pub(crate) struct ReceiptHistory<T> {
    path: PathBuf,
    max: usize,
    items: std::sync::Mutex<Vec<T>>,
}
impl<T: Clone + Serialize + DeserializeOwned> ReceiptHistory<T> {
    pub(crate) fn load(path: PathBuf, max: usize) -> Self {
        let loaded = read_json_opt(&path).unwrap_or_default();
        Self { path, max, items: std::sync::Mutex::new(loaded) }
    }
    pub(crate) fn recent(&self) -> Vec<T> {
        self.items.lock().map(|g| g.clone()).unwrap_or_default()
    }
    pub(crate) fn record(&self, item: T) {
        if let Ok(mut g) = self.items.lock() {
            g.insert(0, item);
            g.truncate(self.max);
            let _ = write_json_pretty_atomically(&self.path, &*g);
        }
    }
}
#[derive(Debug, Error)] pub enum StorageError { #[error("Cloak couldn't read or save a file. Check free space, then try again.")] Io(#[from] io::Error),
    #[error("Cloak couldn't lock or unlock a saved secret: {0}")] Crypto(String), #[error("Cloak couldn't keep a file private to your account. Try again.")]
    Permissions(String), }
#[cfg(any(windows, all(unix, not(target_os = "macos"))))]
fn env_path(var: &str) -> Option<PathBuf> { std::env::var(var).ok().filter(|v| !v.trim().is_empty()).map(PathBuf::from) }
fn home_or_dot() -> PathBuf { user_home_dir().unwrap_or_else(|| PathBuf::from(".")) }
/// Returns the user's home directory across Windows, macOS, and Linux.
pub fn user_home_dir() -> Option<PathBuf> {
    #[cfg(windows)] { env_path("USERPROFILE").or_else(|| { let combined = format!("{}{}", std::env::var("HOMEDRIVE").ok()?, std::env::var("HOMEPATH").ok()?);
            (!combined.trim().is_empty()).then(|| PathBuf::from(combined)) }) }
    #[cfg(not(windows))] { std::env::var_os("HOME").filter(|v| !v.is_empty()).map(PathBuf::from) } }
pub const HANDOFF_KEY_DOMAIN: &[u8] = b"regents-cloak/phone-handoff/key/v1";

/// Keep a previous Mac pairing in its original folder. The helper must see
/// the same TLS identity, device records and revocations on every launch.
pub fn phone_pairing_dir(root: &Path) -> PathBuf {
    #[cfg(target_os = "macos")]
    {
        let previous = root.join("conversations");
        if !root.join("phone-handoff.sealed").try_exists().unwrap_or(true)
            && !root.join("phone-handoff.key").try_exists().unwrap_or(true)
            && previous.join("phone-handoff.sealed").try_exists().unwrap_or(false)
        {
            return previous;
        }
    }
    root.to_owned()
}

/// Default owner-only application support directory for Cloak state, audit logs, and ledgers.
pub fn default_data_dir() -> PathBuf {
    #[cfg(windows)] { env_path("LOCALAPPDATA").map(|p| p.join("Regents").join("Cloak")).unwrap_or_else(|| home_or_dot().join(".cloak")) }
    #[cfg(target_os = "macos")] { home_or_dot().join("Library").join("Application Support").join("Regents Cloak") }
    #[cfg(all(unix, not(target_os = "macos")))]
    { env_path("XDG_DATA_HOME").map(|p| p.join("regents-cloak")).unwrap_or_else(|| home_or_dot().join(".local").join("share").join("regents-cloak")) } }
/// Default owner-only user configuration directory (`$XDG_CONFIG_HOME/regents-cloak` on Linux).
pub fn default_config_dir() -> PathBuf {
    #[cfg(windows)] { env_path("APPDATA").map(|p| p.join("Regents").join("Cloak")).unwrap_or_else(default_data_dir) }
    #[cfg(target_os = "macos")] { default_data_dir() }
    #[cfg(all(unix, not(target_os = "macos")))]
    { env_path("XDG_CONFIG_HOME").map(|p| p.join("regents-cloak")).unwrap_or_else(|| home_or_dot().join(".config").join("regents-cloak")) } }
/// Default owner-only runtime socket directory (`$XDG_RUNTIME_DIR/regents-cloak` on Linux).
pub fn default_runtime_dir() -> PathBuf {
    #[cfg(all(unix, not(target_os = "macos")))] { env_path("XDG_RUNTIME_DIR").map(|p| p.join("regents-cloak")).unwrap_or_else(|| default_data_dir().join("run")) }
    #[cfg(any(windows, target_os = "macos"))] { default_data_dir().join("run") } }
/// 0.11 used “Shielded Wallet”. Reuse its encrypted journals in place. An empty
/// directory, a cached proof or a test-chain rehearsal is not a second wallet.
pub fn shielded_wallet_dir(data_dir: &Path) -> io::Result<PathBuf> {
    fn has_journals(dir: &Path) -> io::Result<bool> {
        reject_symlink_path(dir)?;
        let entries = match fs::read_dir(dir) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
            result => result?,
        };
        let mut saved = false;
        for item in entries {
            let entry = item?;
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if (name.ends_with(".state2") && !name.starts_with("tc-"))
                || (name.ends_with(".state") && !name.contains("-31337-"))
            {
                if !entry.file_type()?.is_file() {
                    return Err(io::Error::new(io::ErrorKind::InvalidData, "Invalid wallet journal"));
                }
                saved = true;
            }
        }
        Ok(saved)
    }

    let current = data_dir.join("shielded-wallet");
    let earlier = data_dir.join("Shielded Wallet");
    match (has_journals(&current)?, has_journals(&earlier)?) {
        (true, true) => Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "Both Shielded Wallet and shielded-wallet contain wallet history. Preserve both copies.",
        )),
        (false, true) => Ok(earlier),
        (_, false) => Ok(current),
    }
}

/// Relative paths inside `default_data_dir()` holding user wallets, ledgers, or custody journals
/// that uninstallers and cleanups MUST preserve (WIN-3).
pub const FINANCIAL_STATE_REL_PATHS: &[&str] = &["credentials.enc", "spend-ledger.json", "bridge-journal.json", "arc-bridge-journal.json",
    "taskmarket/wallet.seal", "taskmarket/journal.json", "taskmarket/config.json", "taskmarket/legal-receipts.seal",
    "taskmarket/tap-keys.seal", "visa/work.seal", "visa/proposals.json", "visa/runtime",
    "monerium/config.json", "monerium/journal-sandbox.json",
    "monerium/journal-production.json", "monerium/accounting.json",
    "poidh/wallet.seal", "poidh/ops.json", "imd/wallet.seal", "imd/journal.json", "imd/proposals.json",
    "tacit/starfish-journal.json", "tacit/starfish-wallet.seal",
    "wallet/accounts.seal", "wallet/accounts.initialized", "wallet/agent-access.seal",
    "wallet/spend-receipts.json", "wallet/shielded-grants.json",
    "shielded-wallet", "Shielded Wallet", "zcash", "Zcash Wallet",];
/// Relative paths inside `default_data_dir()` holding non-financial settings/caches safe to reset.
pub const NON_FINANCIAL_DATA_REL_PATHS: &[&str] = &["config.json", "connected-apps.json", "ai-profile.json", "private-inbox.json",
    "permissions", "knowledge-history", "rag.sqlite", "chat-history.sqlite3", "models", "tor-data", "run",];
/// Removes only non-financial app data under `data_dir`, preserving all wallets, ledgers, and journals.
pub fn purge_non_financial_app_data(data_dir: &Path) -> io::Result<Vec<PathBuf>> { let mut removed = Vec::new(); for rel in NON_FINANCIAL_DATA_REL_PATHS {
        let p = data_dir.join(rel); if p.is_dir() { fs::remove_dir_all(&p)?; removed.push(p); } else if p.exists() { fs::remove_file(&p)?; removed.push(p); } } Ok(removed) }
/// Returns `(modified_time, byte_len)` for cheap external-edit detection across CLI/GUI/Door processes.
pub fn file_stamp(path: &Path) -> Option<(std::time::SystemTime, u64)> { let m = fs::metadata(path).ok()?; Some((m.modified().ok()?, m.len())) }
/// Hold the in-process mutex first, then the OS lock. Never unlink the shared sidecar.
pub fn with_file_lock<T, E: From<io::Error>>(path: &Path, f: impl FnOnce() -> Result<T, E>) -> Result<T, E> {
    use std::fs::TryLockError;
    use std::sync::Mutex;
    use std::time::{Duration, Instant};

    static INPROC: PathKeyedCache<Mutex<()>> = PathKeyedCache::new();
    let parent = parent_or_dot(path);
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("cloak");
    let lock_path = parent.join(format!(".{name}.lock"));
    reject_symlink_path(&lock_path)?;
    make_owner_only_dir(parent)?;
    let mutex = INPROC.get_or_init(&lock_path, Mutex::default);
    let _inproc_guard = mutex.lock().unwrap_or_else(|e| e.into_inner());
    let file = open_verified_regular_file(&lock_path, FileAccess::Lock, "lock file")?
        .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?;
    let start = Instant::now();
    loop {
        match file.try_lock() {
            Ok(()) => return f(),
            Err(TryLockError::Error(e)) => return Err(e.into()),
            Err(TryLockError::WouldBlock) if start.elapsed() >= Duration::from_secs(5) => {
                let msg = format!("timed out waiting for lock {}", lock_path.display());
                return Err(io::Error::new(io::ErrorKind::TimedOut, msg).into());
            }
            Err(TryLockError::WouldBlock) => std::thread::sleep(Duration::from_millis(10)),
        }
    }
}
fn parent_or_dot(path: &Path) -> &Path { path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or_else(|| Path::new(".")) }
/// Creates `dir` (and parents) with owner-only permissions (`0o700` on Unix, owner-only DACL on Windows).
pub fn make_owner_only_dir(dir: &Path) -> io::Result<()> { fs::create_dir_all(dir)?;
    #[cfg(unix)] { use std::os::unix::fs::PermissionsExt; fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?; }
    #[cfg(windows)] windows_impl::set_owner_only_dacl(dir, true)?; Ok(()) }

fn boot_recovery_key(data_dir: &Path) -> PathBuf {
    fs::canonicalize(data_dir).unwrap_or_else(|_| data_dir.to_path_buf())
}

/// Records `data_dir` as recovered for the current process boot.
pub fn mark_boot_recovered(
    recovered: &std::sync::OnceLock<std::sync::Mutex<std::collections::HashSet<PathBuf>>>,
    data_dir: &Path,
) {
    let key = boot_recovery_key(data_dir);
    let set = recovered.get_or_init(|| std::sync::Mutex::new(std::collections::HashSet::new()));
    set.lock().unwrap_or_else(|e| e.into_inner()).insert(key);
}

/// Runs `recover` at most once per process boot per canonicalized `data_dir`.
pub fn recover_once_per_boot<E>(
    recovered: &std::sync::OnceLock<std::sync::Mutex<std::collections::HashSet<PathBuf>>>,
    data_dir: &Path,
    recover: impl FnOnce() -> Result<(), E>,
) -> Result<(), E> {
    let key = boot_recovery_key(data_dir);
    let set = recovered.get_or_init(|| std::sync::Mutex::new(std::collections::HashSet::new()));
    if !set.lock().unwrap_or_else(|e| e.into_inner()).contains(&key) {
        recover()?;
        set.lock().unwrap_or_else(|e| e.into_inner()).insert(key);
    }
    Ok(())
}
#[cfg(windows)]
pub(crate) fn set_hyperv_boot_directory_permissions(dir: &Path) -> io::Result<()> { windows_impl::set_private_dacl(dir, true, true) }
/// Applies owner-only permissions to an existing file (`0o600` on Unix, owner-only DACL on Windows).
pub fn set_owner_only_file_permissions(path: &Path) -> io::Result<()> {
    #[cfg(unix)] { use std::os::unix::fs::PermissionsExt; fs::set_permissions(path, fs::Permissions::from_mode(0o600))?; }
    #[cfg(windows)] windows_impl::set_owner_only_dacl(path, false)?; Ok(()) }
/// Atomically writes `data` to `path` with owner-only permissions (`sync_all` + atomic replace).
pub fn write_owner_only_atomically(path: &Path, data: &[u8]) -> io::Result<()> {
    make_owner_only_dir(parent_or_dot(path))?;
    write_private_file_at_user_path(path, data)
}

/// Keep the file private without changing permissions on an existing user or agent directory.
pub fn write_private_file_at_user_path(path: &Path, data: &[u8]) -> io::Result<()> {
    let parent = parent_or_dot(path);
    if !parent.try_exists()? {
        make_owner_only_dir(parent)?;
    }
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("cloak-data"); let tmp = parent.join(format!(".{name}.{}.tmp", Uuid::new_v4()));
    let res = (|| -> io::Result<()> { let mut f = create_new_owner_only_file(&tmp)?; f.write_all(data)?; f.sync_all()?; drop(f);
        set_owner_only_file_permissions(&tmp)?; atomic_replace(&tmp, path)?;
        #[cfg(windows)] let _ = set_owner_only_file_permissions(path); Ok(()) })(); if res.is_err() { let _ = fs::remove_file(&tmp); } res }
/// Appends a single UTF-8/binary line plus trailing `\n` to an owner-only file.
pub fn append_owner_only_line(path: &Path, line: &[u8]) -> io::Result<()> { make_owner_only_dir(parent_or_dot(path))?; let existed = path.exists();
    let mut opts = OpenOptions::new(); opts.create(true).append(true);
    #[cfg(unix)] { use std::os::unix::fs::OpenOptionsExt; opts.mode(0o600); } let mut f = opts.open(path)?; f.write_all(line)?; if !line.ends_with(b"\n") { f.write_all(b"\n")?; }
    f.flush()?; drop(f); if !existed { set_owner_only_file_permissions(path)?; } Ok(()) }
/// Preserves an unreadable file into an owner-only `.corrupt-<ts>-<id>.<ext>` copy.
pub(crate) fn quarantine_corrupt_file(original: &Path, raw: &[u8], default_stem: &str) -> Option<PathBuf> { let dir = original.parent()?; let ts = Utc::now().timestamp().max(0);
    let stem = original.file_stem().and_then(|s| s.to_str()).unwrap_or(default_stem);
    let ext = original.extension().and_then(|s| s.to_str()).filter(|s| !s.is_empty()).unwrap_or("json");
    let backup = dir.join(format!("{stem}.corrupt-{ts}-{}.{ext}", &Uuid::new_v4().to_string()[..8])); write_owner_only_atomically(&backup, raw).ok()?; Some(backup) }
/// Shared owner-only, fail-closed JSON store backing persistent journals.
#[derive(Debug, Clone)] pub(crate) struct FailClosedJsonStore<T> { path: PathBuf, data: T, corruption_error: Option<String>, quarantined_backup: Option<PathBuf>, }
impl<T: Default + Serialize + DeserializeOwned> FailClosedJsonStore<T> {
    pub(crate) fn open(path: impl Into<PathBuf>, label: &str) -> Self { let path = path.into(); let (data, corruption_error, quarantined_backup) = match fs::read(&path) {
            Ok(bytes) => match serde_json::from_slice::<T>(&bytes) { Ok(data) => (data, None, None), Err(err) => (T::default(),
                    Some(format!("{label} is unreadable and was kept intact ({err}).")), quarantine_corrupt_file(&path, &bytes, "journal"),), },
            Err(err) if err.kind() == io::ErrorKind::NotFound => (T::default(), None, None),
            Err(err) => (T::default(), Some(format!("{label} could not be read ({err}).")), None), }; Self { path, data, corruption_error, quarantined_backup } }
    pub(crate) fn is_corrupted(&self) -> bool { self.corruption_error.is_some() }
    pub(crate) fn corruption_error(&self) -> Option<&str> { self.corruption_error.as_deref() }
    pub(crate) fn quarantined_backup(&self) -> Option<&Path> { self.quarantined_backup.as_deref() }
    pub(crate) fn path(&self) -> &Path { &self.path }
    pub(crate) fn data(&self) -> &T { &self.data }
    pub(crate) fn ensure_healthy(&self) -> Result<(), StorageError> { match &self.corruption_error { Some(err) => Err(StorageError::Crypto(err.clone())), None => Ok(()) } }
    pub(crate) fn mutate_and_persist<R>(&mut self, label: &str, f: impl FnOnce(&mut T) -> R) -> Result<R, StorageError> { self.ensure_healthy()?; let out = f(&mut self.data);
        self.persist(label)?; Ok(out) }
    pub(crate) fn try_mutate_and_persist<R>(&mut self, label: &str, f: impl FnOnce(&mut T) -> Option<R>) -> Result<Option<R>, StorageError> { self.ensure_healthy()?;
        let Some(out) = f(&mut self.data) else { return Ok(None) }; self.persist(label)?; Ok(Some(out)) }
    fn persist(&self, label: &str) -> Result<(), StorageError> { self.ensure_healthy()?;
        let bytes = serde_json::to_vec_pretty(&self.data).map_err(|e| StorageError::Crypto(format!("failed to serialize {label}: {e}")))?;
        write_owner_only_atomically(&self.path, &bytes)?; Ok(()) } }
fn atomic_replace(src: &Path, dst: &Path) -> io::Result<()> {
    #[cfg(unix)] { fs::rename(src, dst) }
    #[cfg(windows)] { windows_impl::move_file_replace(src, dst) } }
/// Honest reporting of the cryptographic backing protecting `SecretStore` at rest.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub enum SecretBacking { WindowsDpapi, MacosKeychain, SecretService, PassphraseDerived, LocalKeyFile }
impl SecretBacking {
    pub const fn label(self) -> &'static str { match self { Self::WindowsDpapi => "Windows DPAPI", Self::MacosKeychain => "macOS Keychain",
            Self::SecretService => "Linux Secret Service", Self::PassphraseDerived => "Passphrase-derived key", Self::LocalKeyFile => "Owner-only key file (0600)", } }
    pub const fn description(self) -> &'static str { match self { Self::WindowsDpapi => "Protected by Windows DPAPI bound to the current Windows user account.",
            Self::MacosKeychain => "Master key stored in your macOS Keychain.", Self::SecretService => "Master key stored in your Linux desktop keyring (org.freedesktop.secrets).",
            Self::PassphraseDerived => "Master key derived on demand from your recovery passphrase (PBKDF2-HMAC-SHA512).",
            Self::LocalKeyFile => "Encrypted with an owner-only (0600) local key file on disk (no OS keyring active).", } }
    pub const fn is_os_managed(self) -> bool { matches!(self, Self::WindowsDpapi | Self::MacosKeychain | Self::SecretService) } }
/// Honest status DTO for UI/CLI reporting of how secrets are sealed on this host (LNX-2).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")] pub struct SecretBackingStatus { pub backing: SecretBacking, pub label: String,
    pub description: String, pub is_os_managed: bool, pub degraded_fallback: bool, pub warning: Option<String>, }
impl SecretBackingStatus {
    pub fn from_backing(backing: SecretBacking) -> Self { let degraded_fallback = backing == SecretBacking::LocalKeyFile;
        let warning = degraded_fallback.then(|| "OS keyring is unavailable; secrets are sealed with an owner-only (0600) local key file next to your data directory.".into());
        Self { backing, label: backing.label().into(), description: backing.description().into(), is_os_managed: backing.is_os_managed(), degraded_fallback, warning } } }
#[cfg(not(windows))] enum UnixSecretMode { Auto, RequireSecretService, LocalKeyFile, Passphrase { passphrase: Zeroizing<String>, rounds: u32 }, }
/// Cross-platform OS-bound secret encryption for sensitive material at rest.
pub struct SecretStore { #[cfg_attr(windows, allow(dead_code))] key_dir: PathBuf,
    #[cfg(not(windows))] mode: UnixSecretMode, }
impl SecretStore { pub const DEFAULT_PASSPHRASE_ROUNDS: u32 = 600_000; pub const MIN_PASSPHRASE_ROUNDS: u32 = 100_000; pub const MAX_PASSPHRASE_ROUNDS: u32 = 5_000_000;
    pub const MIN_PASSPHRASE_LENGTH: usize = 12;
    #[cfg(not(windows))]
    fn with_mode(key_dir: impl Into<PathBuf>, mode: UnixSecretMode) -> Self { Self { key_dir: key_dir.into(), mode } }
    pub fn new(key_dir: impl Into<PathBuf>) -> Self {
        #[cfg(windows)] { Self { key_dir: key_dir.into() } }
        #[cfg(not(windows))] { Self::with_mode(key_dir, UnixSecretMode::Auto) } }
    pub fn default_store() -> Self { Self::new(default_data_dir()) }
    pub fn with_local_key_file(key_dir: impl Into<PathBuf>) -> Self {
        #[cfg(windows)] { Self { key_dir: key_dir.into() } }
        #[cfg(not(windows))] { Self::with_mode(key_dir, UnixSecretMode::LocalKeyFile) } }
    pub fn with_required_secret_service(key_dir: impl Into<PathBuf>) -> Self {
        #[cfg(windows)] { Self { key_dir: key_dir.into() } }
        #[cfg(not(windows))] { Self::with_mode(key_dir, UnixSecretMode::RequireSecretService) } }
    pub fn with_passphrase(key_dir: impl Into<PathBuf>, passphrase: impl Into<String>) -> Result<Self, StorageError> {
        Self::with_passphrase_rounds(key_dir, passphrase, Self::DEFAULT_PASSPHRASE_ROUNDS) }
    pub fn with_passphrase_rounds(key_dir: impl Into<PathBuf>, passphrase: impl Into<String>, rounds: u32) -> Result<Self, StorageError> { let pass = passphrase.into();
        if pass.trim().chars().count() < Self::MIN_PASSPHRASE_LENGTH {
            return Err(StorageError::Crypto(format!("passphrase must be at least {} characters", Self::MIN_PASSPHRASE_LENGTH))); }
        if !(Self::MIN_PASSPHRASE_ROUNDS..=Self::MAX_PASSPHRASE_ROUNDS).contains(&rounds) { return Err(StorageError::Crypto("PBKDF2 round count out of allowed range".into())); }
        #[cfg(windows)] { let _ = (pass, rounds); Ok(Self { key_dir: key_dir.into() }) }
        #[cfg(not(windows))] { Ok(Self::with_mode(key_dir, UnixSecretMode::Passphrase { passphrase: Zeroizing::new(pass), rounds })) } }
    pub fn is_secret_service_available() -> bool {
        #[cfg(all(target_os = "linux", feature = "linux-keyring"))]
        { linux_keyring_impl::probe_available() }
        #[cfg(all(target_os = "linux", not(feature = "linux-keyring")))]
        { linux_secret_tool_impl::probe_available() }
        #[cfg(not(target_os = "linux"))]
        { false }
    }
    #[cfg(not(windows))]
    fn is_macos_keychain_available_for(key_dir: &Path) -> bool {
        #[cfg(target_os = "macos")] { macos_keychain_impl::is_available(Some(key_dir)) }
        #[cfg(not(target_os = "macos"))] { let _ = key_dir; false } }
    #[cfg(not(windows))]
    pub(crate) fn plaintext_keyfile_fallback_gate(is_test: bool, allow_env: Option<&str>) -> bool {
        is_test || allow_env.map(str::trim) == Some("1")
    }
    #[cfg(not(windows))]
    fn allow_plaintext_keyfile_fallback(&self) -> bool {
        let env_val = std::env::var("CLOAK_ALLOW_PLAINTEXT_KEYFILE").ok();
        if Self::plaintext_keyfile_fallback_gate(cfg!(test), env_val.as_deref()) {
            return true;
        }
        // In debug-build workspace tests (cloak-door / cloak-ffi / cloak-cli), macOS temp-dir stores
        // intentionally avoid mutating the developer's live login Keychain. Never allow in release builds.
        #[cfg(all(target_os = "macos", debug_assertions))]
        if macos_keychain_impl::is_temp_dir(&self.key_dir) {
            return true;
        }
        false
    }
    pub fn backing(&self) -> SecretBacking {
        #[cfg(windows)] { SecretBacking::WindowsDpapi }
        #[cfg(not(windows))] match &self.mode { UnixSecretMode::LocalKeyFile => SecretBacking::LocalKeyFile, UnixSecretMode::Passphrase { .. } => SecretBacking::PassphraseDerived,
            UnixSecretMode::RequireSecretService => SecretBacking::SecretService, UnixSecretMode::Auto => {
                if Self::is_macos_keychain_available_for(&self.key_dir) { SecretBacking::MacosKeychain }
                else if Self::is_secret_service_available() { SecretBacking::SecretService } else { SecretBacking::LocalKeyFile } } } }
    /// Inspects the envelope header of sealed ciphertext to report its ACTUAL backing at rest (LNX-2/CMN-11).
    pub fn envelope_backing(ciphertext: &[u8]) -> Option<SecretBacking> {
        #[cfg(windows)] { let _ = ciphertext; Some(SecretBacking::WindowsDpapi) }
        #[cfg(not(windows))] match ciphertext.get(..8)? { m if m == Self::UNIX_MAGIC_LOCAL => Some(SecretBacking::LocalKeyFile),
            m if m == Self::UNIX_MAGIC_SECRET_SERVICE => Some(SecretBacking::SecretService), m if m == Self::UNIX_MAGIC_PASSPHRASE => Some(SecretBacking::PassphraseDerived),
            m if m == Self::UNIX_MAGIC_MACOS_KEYCHAIN => Some(SecretBacking::MacosKeychain), _ => None, } }
    pub fn file_backing(path: &Path) -> Option<SecretBacking> {
        #[cfg(windows)]
        {
            fs::metadata(path)
                .ok()
                .filter(|m| m.is_file())
                .map(|_| SecretBacking::WindowsDpapi)
        }
        #[cfg(not(windows))]
        {
            let mut hdr = [0u8; 8];
            fs::File::open(path)
                .and_then(|mut f| f.read_exact(&mut hdr))
                .ok()
                .and_then(|()| Self::envelope_backing(&hdr))
        }
    }
    pub fn backing_status(&self) -> SecretBackingStatus { SecretBackingStatus::from_backing(self.backing()) }
    pub fn legacy_local_key_path(&self) -> PathBuf { self.key_dir.join(".cloak-secret-key") }
    /// Clears and zeroizes all in-memory cached master keys for this process.
    pub fn clear_cached_keys() {
        #[cfg(not(windows))]
        master_key_cache::clear_all();
    }
    /// Clears and zeroizes in-memory cached master keys scoped to `dir`.
    pub fn clear_cached_keys_for_dir(dir: &Path) {
        #[cfg(not(windows))]
        master_key_cache::clear_dir(dir);
        #[cfg(windows)]
        let _ = dir;
    }
    pub fn protect(&self, plaintext: &[u8], entropy: &[u8]) -> Result<Vec<u8>, StorageError> {
        #[cfg(windows)] { windows_impl::dpapi_protect(plaintext, entropy) }
        #[cfg(not(windows))] { self.unix_protect(plaintext, entropy) } }
    pub fn unprotect(&self, ciphertext: &[u8], entropy: &[u8]) -> Result<Vec<u8>, StorageError> {
        #[cfg(windows)] { windows_impl::dpapi_unprotect(ciphertext, entropy) }
        #[cfg(not(windows))] { self.unix_unprotect(ciphertext, entropy) } }
    pub fn save_sealed_json_with_stats<T: Serialize>(
        &self,
        path: &Path,
        value: &T,
        entropy: &[u8],
    ) -> Result<(u64, Option<SecretBacking>), StorageError> {
        let plain = Zeroizing::new(
            serde_json::to_vec(value)
                .map_err(|e| StorageError::Crypto(format!("serialize sealed JSON: {e}")))?,
        );
        let sealed = self.protect(&plain, entropy)?;
        write_owner_only_atomically(path, &sealed)?;
        Ok((sealed.len() as u64, Self::envelope_backing(&sealed)))
    }
    pub fn save_sealed_json<T: Serialize>(&self, path: &Path, value: &T, entropy: &[u8]) -> Result<(), StorageError> {
        self.save_sealed_json_with_stats(path, value, entropy).map(|_| ())
    }
    pub fn load_sealed_json_with_stats<T: DeserializeOwned>(
        &self,
        path: &Path,
        entropy: &[u8],
    ) -> Result<Option<(T, u64, Option<SecretBacking>)>, StorageError> {
        let raw = match fs::read(path) {
            Ok(b) => b,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        let stats = (raw.len() as u64, Self::envelope_backing(&raw));
        let plain = Zeroizing::new(self.unprotect(&raw, entropy)?);
        let value = serde_json::from_slice(&plain)
            .map_err(|e| StorageError::Crypto(format!("parse sealed JSON: {e}")))?;
        Ok(Some((value, stats.0, stats.1)))
    }
    pub fn load_sealed_json<T: DeserializeOwned>(&self, path: &Path, entropy: &[u8]) -> Result<Option<T>, StorageError> {
        Ok(self.load_sealed_json_with_stats(path, entropy)?.map(|(v, _, _)| v))
    }
    #[cfg(not(windows))] const UNIX_MAGIC_LOCAL: &'static [u8; 8] = b"CLKSEC01";
    #[cfg(not(windows))] const UNIX_MAGIC_SECRET_SERVICE: &'static [u8; 8] = b"CLKSEC02";
    #[cfg(not(windows))] const UNIX_MAGIC_PASSPHRASE: &'static [u8; 8] = b"CLKSEC03";
    #[cfg(not(windows))] const UNIX_MAGIC_MACOS_KEYCHAIN: &'static [u8; 8] = b"CLKSEC04";
    #[cfg(not(windows))]
    fn load_or_create_unix_key(&self) -> Result<Zeroizing<[u8; 32]>, StorageError> {
        let path = self.key_dir.join(".cloak-secret-key");
        reject_symlink_path(&path)?;
        let expected_stamp = master_key_cache::local_file_stamp(&path);
        let resolved = master_key_cache::get_or_load_local(
            &self.key_dir,
            expected_stamp,
            || {
                with_file_lock(&path, || {
                    if let Some(key) = read_local_key(&path)? {
                        return Ok(key);
                    }
                    let mut key = Zeroizing::new([0u8; 32]);
                    OsRng.fill_bytes(&mut *key);
                    write_owner_only_atomically(&path, &*key)?;
                    Ok(*key)
                })
            },
            || master_key_cache::local_file_stamp(&path),
        )?;
        Ok(resolved.key)
    }
    #[cfg(not(windows))]
    fn read_local_key_checked(
        &self,
        legacy_path: &Path,
        allow_cache: bool,
    ) -> Result<Option<master_key_cache::ResolvedMasterKey>, StorageError> {
        let expected_stamp = master_key_cache::local_file_stamp(legacy_path);
        if allow_cache && expected_stamp.is_some() {
            let cache_key = master_key_cache::make_key(
                &self.key_dir,
                None,
                master_key_cache::MasterKeySlot::LocalKeyFile,
            );
            if let Some(cached) = master_key_cache::get_matching_local(&cache_key, expected_stamp) {
                return Ok(Some(master_key_cache::ResolvedMasterKey {
                    key: cached,
                    cached_from: Some(cache_key),
                }));
            }
        }
        let start_epoch = master_key_cache::current_epoch();
        let Some(raw) = with_file_lock(legacy_path, || read_local_key(legacy_path))? else {
            master_key_cache::evict_local_key_for_dir(&self.key_dir);
            return Ok(None);
        };
        let key = Zeroizing::new(raw);
        if let Some(stamp) = master_key_cache::local_file_stamp(legacy_path) {
            master_key_cache::store_local_if_epoch(&self.key_dir, start_epoch, &key, stamp);
        }
        Ok(Some(master_key_cache::ResolvedMasterKey {
            key,
            cached_from: None,
        }))
    }
    #[cfg(not(windows))]
    fn load_secret_service_key_checked(
        &self,
        create: bool,
        allow_cache: bool,
    ) -> Result<master_key_cache::ResolvedMasterKey, StorageError> {
        #[cfg(target_os = "linux")]
        {
            #[cfg(feature = "linux-keyring")]
            use linux_keyring_impl as keyring;
            #[cfg(not(feature = "linux-keyring"))]
            use linux_secret_tool_impl as keyring;
            if std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_none() {
                return Err(StorageError::Crypto(concat!(
                    "Freedesktop Secret Service (org.freedesktop.secrets) is unavailable in this ",
                    "session; unlock your keyring or use a passphrase.",
                ).into()));
            }
            master_key_cache::get_or_load_keyring(
                &self.key_dir,
                None,
                master_key_cache::MasterKeySlot::SecretService,
                allow_cache,
                || {
                    with_file_lock(&self.legacy_local_key_path(), || {
                        keyring::load_master_key(&self.key_dir, create)
                    })
                },
            )
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = (create, allow_cache);
            Err(StorageError::Crypto(concat!(
                "Freedesktop Secret Service (org.freedesktop.secrets) is unavailable in this ",
                "session; unlock your keyring, use a passphrase, or set ",
                "CLOAK_ALLOW_PLAINTEXT_KEYFILE=1 explicitly.",
            ).into()))
        }
    }
    #[cfg(not(windows))]
    fn has_cached_secret_service_key(&self) -> bool {
        #[cfg(target_os = "linux")]
        {
            if std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_none() {
                return false;
            }
            let key = master_key_cache::make_key(
                &self.key_dir,
                None,
                master_key_cache::MasterKeySlot::SecretService,
            );
            master_key_cache::contains(&key)
        }
        #[cfg(not(target_os = "linux"))]
        {
            false
        }
    }
    #[cfg(not(windows))]
    fn load_macos_keychain_key_checked(
        &self,
        create: bool,
        allow_cache: bool,
    ) -> Result<master_key_cache::ResolvedMasterKey, StorageError> {
        #[cfg(target_os = "macos")]
        {
            macos_keychain_impl::load_master_key_checked(&self.key_dir, create, allow_cache)
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = (create, allow_cache);
            Err(StorageError::Crypto("macOS Keychain is only available on macOS.".into()))
        }
    }
    #[cfg(not(windows))]
    fn resolve_symmetric_key(
        &self,
        magic: &[u8],
        allow_cache: bool,
    ) -> Result<master_key_cache::ResolvedMasterKey, StorageError> {
        if magic == Self::UNIX_MAGIC_MACOS_KEYCHAIN {
            return self.load_macos_keychain_key_checked(false, allow_cache);
        }
        if magic == Self::UNIX_MAGIC_SECRET_SERVICE {
            return self.load_secret_service_key_checked(false, allow_cache);
        }
        let legacy_path = self.key_dir.join(".cloak-secret-key");
        reject_symlink_path(&legacy_path)?;
        let legacy = match fs::symlink_metadata(&legacy_path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                master_key_cache::evict_local_key_for_dir(&self.key_dir);
                None
            }
            _ => self.read_local_key_checked(&legacy_path, allow_cache)?,
        };
        if let Some(resolved) = legacy {
            // Automatically migrate legacy plaintext key into OS keyring when available.
            #[cfg(target_os = "macos")]
            if Self::is_macos_keychain_available_for(&self.key_dir)
                && let Ok(kc) = self.load_macos_keychain_key_checked(false, allow_cache)
                && kc.cached_from.is_some()
                && crate::state::constant_time_eq(&*kc.key, &*resolved.key)
            {
                let _ = with_file_lock::<_, StorageError>(&legacy_path, || {
                    cleanup_matching_legacy_key(&legacy_path, &kc.key);
                    Ok(())
                });
            }
            #[cfg(target_os = "linux")]
            if ((allow_cache && self.has_cached_secret_service_key())
                || Self::is_secret_service_available())
                && let Ok(ss) = self.load_secret_service_key_checked(true, allow_cache)
                && ss.cached_from.is_some()
                && crate::state::constant_time_eq(&*ss.key, &*resolved.key)
            {
                let _ = with_file_lock::<_, StorageError>(&legacy_path, || {
                    cleanup_matching_legacy_key(&legacy_path, &ss.key);
                    Ok(())
                });
            }
            Ok(resolved)
        } else if Self::is_macos_keychain_available_for(&self.key_dir) {
            self.load_macos_keychain_key_checked(false, allow_cache)
        } else if (allow_cache && self.has_cached_secret_service_key())
            || Self::is_secret_service_available()
        {
            self.load_secret_service_key_checked(false, allow_cache)
        } else {
            Err(StorageError::Crypto("local secret master key not found".into()))
        }
    }
    #[cfg(not(windows))]
    fn seal_envelope(prefix: &[u8], key: &mut [u8; 32], plaintext: &[u8], aad: &[u8]) -> Result<Vec<u8>, StorageError> {
        let cipher = ChaCha20Poly1305::new_from_slice(key).map_err(|e| StorageError::Crypto(e.to_string()))?; key.zeroize(); let mut nonce = [0u8; 12];
        OsRng.fill_bytes(&mut nonce);
        let sealed = cipher.encrypt(Nonce::from_slice(&nonce), Payload { msg: plaintext, aad }).map_err(|_| StorageError::Crypto("encryption failed".into()))?;
        let mut out = Vec::with_capacity(prefix.len() + 12 + sealed.len()); out.extend_from_slice(prefix); out.extend_from_slice(&nonce); out.extend_from_slice(&sealed); Ok(out) }
    #[cfg(not(windows))]
    fn open_with_key(key: &mut [u8; 32], nonce: &[u8], body: &[u8], aad: &[u8]) -> Result<Vec<u8>, StorageError> {
        let cipher = ChaCha20Poly1305::new_from_slice(key).map_err(|e| StorageError::Crypto(e.to_string()))?; key.zeroize();
        cipher.decrypt(Nonce::from_slice(nonce), Payload { msg: body, aad }).map_err(|_| StorageError::Crypto("authentication failed".into())) }
    #[cfg(not(windows))]
    fn derive_passphrase_key(passphrase: &str, salt: &[u8; 32], rounds: u32) -> [u8; 32] { let mut key = [0u8; 32];
        pbkdf2_hmac::<Sha512>(passphrase.as_bytes(), salt, rounds, &mut key); key }
    #[cfg(not(windows))]
    fn passphrase_aad(entropy: &[u8], rounds: u32, salt: &[u8; 32]) -> Vec<u8> { [entropy, b"|CLKSEC03|", &rounds.to_be_bytes(), salt].concat() }
    #[cfg(not(windows))]
    fn unix_protect(&self, plaintext: &[u8], entropy: &[u8]) -> Result<Vec<u8>, StorageError> {
        match &self.mode {
            UnixSecretMode::LocalKeyFile => {
                let mut key = self.load_or_create_unix_key()?;
                Self::seal_envelope(Self::UNIX_MAGIC_LOCAL, &mut key, plaintext, entropy)
            }
            UnixSecretMode::RequireSecretService => {
                let mut resolved = self.load_secret_service_key_checked(true, true)?;
                Self::seal_envelope(
                    Self::UNIX_MAGIC_SECRET_SERVICE,
                    &mut resolved.key,
                    plaintext,
                    entropy,
                )
            }
            UnixSecretMode::Auto => {
                if Self::is_macos_keychain_available_for(&self.key_dir) {
                    let mut resolved = self.load_macos_keychain_key_checked(true, true)?;
                    return Self::seal_envelope(
                        Self::UNIX_MAGIC_MACOS_KEYCHAIN,
                        &mut resolved.key,
                        plaintext,
                        entropy,
                    );
                }
                #[cfg(target_os = "linux")]
                if std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_some() {
                    match self.load_secret_service_key_checked(true, true) {
                        Ok(mut resolved) => {
                            return Self::seal_envelope(
                                Self::UNIX_MAGIC_SECRET_SERVICE,
                                &mut resolved.key,
                                plaintext,
                                entropy,
                            );
                        }
                        Err(err) if !self.allow_plaintext_keyfile_fallback() => return Err(err),
                        Err(_) => {}
                    }
                }
                if !self.allow_plaintext_keyfile_fallback() {
                    return Err(StorageError::Crypto(concat!(
                        "OS keyring (macOS Keychain / Freedesktop Secret Service) is unavailable; ",
                        "refusing to create a plaintext .cloak-secret-key file unless ",
                        "CLOAK_ALLOW_PLAINTEXT_KEYFILE=1 is set explicitly.",
                    ).into()));
                }
                let mut key = self.load_or_create_unix_key()?;
                Self::seal_envelope(Self::UNIX_MAGIC_LOCAL, &mut key, plaintext, entropy)
            }
            UnixSecretMode::Passphrase { passphrase, rounds } => {
                let mut salt = [0u8; 32];
                OsRng.fill_bytes(&mut salt);
                let mut key = Zeroizing::new(Self::derive_passphrase_key(passphrase.as_str(), &salt, *rounds));
                let aad = Self::passphrase_aad(entropy, *rounds, &salt);
                let prefix = [Self::UNIX_MAGIC_PASSPHRASE.as_slice(), &rounds.to_be_bytes(), &salt].concat();
                Self::seal_envelope(&prefix, &mut key, plaintext, &aad)
            }
        }
    }
    #[cfg(not(windows))]
    fn unix_unprotect(&self, ciphertext: &[u8], entropy: &[u8]) -> Result<Vec<u8>, StorageError> {
        let invalid = || StorageError::Crypto("invalid secret envelope header".into());
        if ciphertext.len() < 8 {
            return Err(invalid());
        }
        match &ciphertext[..8] {
            m if m == Self::UNIX_MAGIC_LOCAL
                || m == Self::UNIX_MAGIC_SECRET_SERVICE
                || m == Self::UNIX_MAGIC_MACOS_KEYCHAIN =>
            {
                if ciphertext.len() < 36 {
                    return Err(invalid());
                }
                let mut resolved = self.resolve_symmetric_key(m, true)?;
                match Self::open_with_key(
                    &mut resolved.key,
                    &ciphertext[8..20],
                    &ciphertext[20..],
                    entropy,
                ) {
                    Ok(plain) => Ok(plain),
                    Err(err) => {
                        let Some(cache_key) = resolved.cached_from else {
                            return Err(err);
                        };
                        // Cached key failed AEAD authentication: evict and retry once from the
                        // authoritative OS keyring/disk to handle external key rotation cleanly.
                        master_key_cache::evict(&cache_key);
                        let mut fresh = self.resolve_symmetric_key(m, false)?;
                        Self::open_with_key(
                            &mut fresh.key,
                            &ciphertext[8..20],
                            &ciphertext[20..],
                            entropy,
                        )
                    }
                }
            }
            m if m == Self::UNIX_MAGIC_PASSPHRASE => {
                if ciphertext.len() < 72 {
                    return Err(invalid());
                }
                let UnixSecretMode::Passphrase { passphrase, .. } = &self.mode else {
                    return Err(StorageError::Crypto(
                        "passphrase required to unlock CLKSEC03 secret envelope".into(),
                    ));
                };
                let rounds = u32::from_be_bytes(ciphertext[8..12].try_into().unwrap());
                if !(Self::MIN_PASSPHRASE_ROUNDS..=Self::MAX_PASSPHRASE_ROUNDS).contains(&rounds) {
                    return Err(StorageError::Crypto(
                        "invalid PBKDF2 round count in secret envelope".into(),
                    ));
                }
                let salt: [u8; 32] = ciphertext[12..44].try_into().unwrap();
                let mut key = Zeroizing::new(Self::derive_passphrase_key(passphrase.as_str(), &salt, rounds));
                let aad = Self::passphrase_aad(entropy, rounds, &salt);
                Self::open_with_key(&mut key, &ciphertext[44..56], &ciphertext[56..], &aad)
            }
            _ => Err(invalid()),
        }
    } }
#[cfg(not(windows))]
mod master_key_cache {
    use std::collections::HashMap;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex, OnceLock};
    use zeroize::Zeroizing;

    use super::{StorageError, canonical_path_best_effort};

    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    #[allow(dead_code)]
    pub(super) enum MasterKeySlot {
        LocalKeyFile,
        MacosKeychain,
        SecretService,
    }

    #[derive(Debug, Clone, PartialEq, Eq, Hash)]
    pub(super) struct MasterKeyCacheKey {
        canonical_key_dir: PathBuf,
        custom_keychain_path: Option<PathBuf>,
        #[cfg(target_os = "linux")]
        dbus_session_bus: Option<std::ffi::OsString>,
        slot: MasterKeySlot,
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub(super) struct LocalKeyFileStamp {
        #[cfg(unix)]
        dev: u64,
        #[cfg(unix)]
        ino: u64,
        modified: Option<std::time::SystemTime>,
        len: u64,
    }

    pub(super) struct ResolvedMasterKey {
        pub(super) key: Zeroizing<[u8; 32]>,
        pub(super) cached_from: Option<MasterKeyCacheKey>,
    }

    struct CachedMasterKey {
        // Heap-boxed so HashMap growth moves only a pointer and never leaves
        // unzeroed copies of key material in resized table buckets.
        key: Box<Zeroizing<[u8; 32]>>,
        local_file_stamp: Option<LocalKeyFileStamp>,
    }

    static CACHE: OnceLock<Mutex<HashMap<MasterKeyCacheKey, CachedMasterKey>>> = OnceLock::new();
    static LOAD_LOCKS: OnceLock<Mutex<HashMap<MasterKeyCacheKey, Arc<Mutex<()>>>>> = OnceLock::new();
    // Monotonic invalidation epoch: prevents an in-flight OS keyring load started before a
    // session lock or eviction from re-populating RAM after cached keys were wiped.
    static CACHE_EPOCH: AtomicU64 = AtomicU64::new(0);
    // Tracks active LocalKeyFile cache entries so migrated CLKSEC01 hot loops skip mutex/realpath
    // when no local key file entries are cached.
    static LOCAL_KEY_ENTRIES: AtomicUsize = AtomicUsize::new(0);

    fn cache() -> &'static Mutex<HashMap<MasterKeyCacheKey, CachedMasterKey>> {
        CACHE.get_or_init(|| Mutex::new(HashMap::new()))
    }

    fn load_locks() -> &'static Mutex<HashMap<MasterKeyCacheKey, Arc<Mutex<()>>>> {
        LOAD_LOCKS.get_or_init(|| Mutex::new(HashMap::new()))
    }

    pub(super) fn current_epoch() -> u64 {
        CACHE_EPOCH.load(Ordering::Acquire)
    }

    pub(super) fn make_key(
        key_dir: &Path,
        custom_keychain_path: Option<&Path>,
        slot: MasterKeySlot,
    ) -> MasterKeyCacheKey {
        MasterKeyCacheKey {
            canonical_key_dir: canonical_path_best_effort(key_dir),
            custom_keychain_path: custom_keychain_path.map(canonical_path_best_effort),
            #[cfg(target_os = "linux")]
            dbus_session_bus: (slot == MasterKeySlot::SecretService)
                .then(|| std::env::var_os("DBUS_SESSION_BUS_ADDRESS"))
                .flatten(),
            slot,
        }
    }

    pub(super) fn local_file_stamp(path: &Path) -> Option<LocalKeyFileStamp> {
        let meta = std::fs::symlink_metadata(path).ok()?;
        if meta.file_type().is_symlink() || !meta.is_file() || meta.len() != 32 {
            return None;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            if meta.nlink() != 1 {
                return None;
            }
            Some(LocalKeyFileStamp {
                dev: meta.dev(),
                ino: meta.ino(),
                modified: meta.modified().ok(),
                len: meta.len(),
            })
        }
        #[cfg(not(unix))]
        Some(LocalKeyFileStamp {
            modified: meta.modified().ok(),
            len: meta.len(),
        })
    }

    fn get_matching(
        key: &MasterKeyCacheKey,
        expected_stamp: Option<LocalKeyFileStamp>,
    ) -> Option<Zeroizing<[u8; 32]>> {
        let g = cache().lock().unwrap_or_else(|e| e.into_inner());
        let entry = g.get(key)?;
        if key.slot == MasterKeySlot::LocalKeyFile
            && (expected_stamp.is_none() || entry.local_file_stamp != expected_stamp)
        {
            return None;
        }
        Some(Zeroizing::new(**entry.key))
    }

    pub(super) fn get_matching_local(
        key: &MasterKeyCacheKey,
        expected_stamp: Option<LocalKeyFileStamp>,
    ) -> Option<Zeroizing<[u8; 32]>> {
        get_matching(key, expected_stamp)
    }

    #[cfg(target_os = "linux")]
    pub(super) fn contains(key: &MasterKeyCacheKey) -> bool {
        cache().lock().unwrap_or_else(|e| e.into_inner()).contains_key(key)
    }

    fn load_lock_for(key: &MasterKeyCacheKey) -> Arc<Mutex<()>> {
        let mut locks = load_locks().lock().unwrap_or_else(|e| e.into_inner());
        Arc::clone(locks.entry(key.clone()).or_insert_with(|| Arc::new(Mutex::new(()))))
    }

    fn sync_local_count(map: &HashMap<MasterKeyCacheKey, CachedMasterKey>) {
        let count = map
            .keys()
            .filter(|k| k.slot == MasterKeySlot::LocalKeyFile)
            .count();
        LOCAL_KEY_ENTRIES.store(count, Ordering::Release);
    }

    fn store_if_epoch(
        final_key: MasterKeyCacheKey,
        start_epoch: u64,
        key: &[u8; 32],
        stamp: Option<LocalKeyFileStamp>,
    ) {
        if final_key.slot == MasterKeySlot::LocalKeyFile && stamp.is_none() {
            return;
        }
        let is_local = final_key.slot == MasterKeySlot::LocalKeyFile;
        let mut g = cache().lock().unwrap_or_else(|e| e.into_inner());
        if CACHE_EPOCH.load(Ordering::Acquire) == start_epoch {
            let prev = g.insert(
                final_key,
                CachedMasterKey {
                    key: Box::new(Zeroizing::new(*key)),
                    local_file_stamp: stamp,
                },
            );
            if is_local && prev.is_none() {
                LOCAL_KEY_ENTRIES.fetch_add(1, Ordering::AcqRel);
            }
        }
    }

    pub(super) fn store_local_if_epoch(
        key_dir: &Path,
        start_epoch: u64,
        key: &[u8; 32],
        stamp: LocalKeyFileStamp,
    ) {
        store_if_epoch(
            make_key(key_dir, None, MasterKeySlot::LocalKeyFile),
            start_epoch,
            key,
            Some(stamp),
        );
    }

    struct CacheSpec<'a> {
        key_dir: &'a Path,
        custom_keychain_path: Option<&'a Path>,
        slot: MasterKeySlot,
        allow_cache: bool,
        expected_stamp: Option<LocalKeyFileStamp>,
    }

    fn get_or_load_inner<F, S>(
        spec: CacheSpec<'_>,
        load: F,
        post_stamp: S,
    ) -> Result<ResolvedMasterKey, StorageError>
    where
        F: FnOnce() -> Result<[u8; 32], StorageError>,
        S: FnOnce() -> Option<LocalKeyFileStamp>,
    {
        let initial_key = make_key(spec.key_dir, spec.custom_keychain_path, spec.slot);
        if spec.allow_cache
            && let Some(key) = get_matching(&initial_key, spec.expected_stamp)
        {
            return Ok(ResolvedMasterKey {
                key,
                cached_from: Some(initial_key),
            });
        }
        let flight_lock = load_lock_for(&initial_key);
        let _flight_guard = flight_lock.lock().unwrap_or_else(|e| e.into_inner());
        if spec.allow_cache {
            let recheck_key = make_key(spec.key_dir, spec.custom_keychain_path, spec.slot);
            if let Some(key) = get_matching(&recheck_key, spec.expected_stamp) {
                return Ok(ResolvedMasterKey {
                    key,
                    cached_from: Some(recheck_key),
                });
            }
        }
        let start_epoch = CACHE_EPOCH.load(Ordering::Acquire);
        let loaded = Zeroizing::new(load()?);
        let final_key = make_key(spec.key_dir, spec.custom_keychain_path, spec.slot);
        store_if_epoch(final_key, start_epoch, &loaded, post_stamp());
        Ok(ResolvedMasterKey {
            key: loaded,
            cached_from: None,
        })
    }

    pub(super) fn get_or_load_keyring<F>(
        key_dir: &Path,
        custom_keychain_path: Option<&Path>,
        slot: MasterKeySlot,
        allow_cache: bool,
        load: F,
    ) -> Result<ResolvedMasterKey, StorageError>
    where
        F: FnOnce() -> Result<[u8; 32], StorageError>,
    {
        get_or_load_inner(
            CacheSpec {
                key_dir,
                custom_keychain_path,
                slot,
                allow_cache,
                expected_stamp: None,
            },
            load,
            || None,
        )
    }

    pub(super) fn get_or_load_local<F, S>(
        key_dir: &Path,
        expected_stamp: Option<LocalKeyFileStamp>,
        load: F,
        post_stamp: S,
    ) -> Result<ResolvedMasterKey, StorageError>
    where
        F: FnOnce() -> Result<[u8; 32], StorageError>,
        S: FnOnce() -> Option<LocalKeyFileStamp>,
    {
        get_or_load_inner(
            CacheSpec {
                key_dir,
                custom_keychain_path: None,
                slot: MasterKeySlot::LocalKeyFile,
                allow_cache: expected_stamp.is_some(),
                expected_stamp,
            },
            load,
            post_stamp,
        )
    }

    pub(super) fn evict(key: &MasterKeyCacheKey) {
        let mut g = cache().lock().unwrap_or_else(|e| e.into_inner());
        CACHE_EPOCH.fetch_add(1, Ordering::AcqRel);
        if g.remove(key).is_some() && key.slot == MasterKeySlot::LocalKeyFile {
            sync_local_count(&g);
        }
    }

    pub(super) fn evict_local_key_for_dir(dir: &Path) {
        if LOCAL_KEY_ENTRIES.load(Ordering::Acquire) == 0 {
            return;
        }
        let key = make_key(dir, None, MasterKeySlot::LocalKeyFile);
        let mut g = cache().lock().unwrap_or_else(|e| e.into_inner());
        if g.remove(&key).is_some() {
            sync_local_count(&g);
        }
    }

    pub(super) fn clear_all() {
        let mut g = cache().lock().unwrap_or_else(|e| e.into_inner());
        CACHE_EPOCH.fetch_add(1, Ordering::AcqRel);
        g.clear();
        LOCAL_KEY_ENTRIES.store(0, Ordering::Release);
        drop(g);
        let mut locks = load_locks().lock().unwrap_or_else(|e| e.into_inner());
        locks.retain(|_, lock| Arc::strong_count(lock) > 1);
    }

    pub(super) fn clear_dir(dir: &Path) {
        let canon = canonical_path_best_effort(dir);
        let mut g = cache().lock().unwrap_or_else(|e| e.into_inner());
        CACHE_EPOCH.fetch_add(1, Ordering::AcqRel);
        g.retain(|k, _| k.canonical_key_dir != canon && k.canonical_key_dir != dir);
        sync_local_count(&g);
        drop(g);
        let mut locks = load_locks().lock().unwrap_or_else(|e| e.into_inner());
        locks.retain(|k, lock| {
            Arc::strong_count(lock) > 1
                || (k.canonical_key_dir != canon && k.canonical_key_dir != dir)
        });
    }
}
#[cfg(not(windows))]
fn key_dir_fingerprint(key_dir: &Path, create_or_chmod: bool) -> String {
    use sha2::{Digest, Sha256};
    if create_or_chmod {
        let _ = make_owner_only_dir(key_dir);
    }
    let canonical = key_dir.canonicalize().unwrap_or_else(|_| key_dir.to_path_buf());
    hex::encode(Sha256::digest(canonical.to_string_lossy().as_bytes()))
}
#[cfg(any(target_os = "macos", target_os = "linux", test))]
fn decode_hex_key_32(stdout: &[u8]) -> Option<[u8; 32]> {
    let text = Zeroizing::new(String::from_utf8_lossy(stdout).trim().to_string());
    let raw = Zeroizing::new(hex::decode(text.as_str()).ok()?);
    if raw.len() != 32 { return None; }
    let mut key = [0u8; 32];
    key.copy_from_slice(&raw);
    Some(key)
}
/// Decodes a 32-byte master key stored in Freedesktop Secret Service as canonical 64-char ASCII hex
/// (shared between `cloak` CLI and `regents-cloak` desktop), while remaining backward-compatible
/// with legacy 32-byte raw binary secrets written by earlier `oo7` builds.
#[cfg(any(target_os = "linux", test))]
fn decode_secret_service_master_key(raw: &[u8]) -> Option<[u8; 32]> {
    if let Some(key) = decode_hex_key_32(raw) {
        return Some(key);
    }
    if raw.len() == 32 {
        let mut key = [0u8; 32];
        key.copy_from_slice(raw);
        return Some(key);
    }
    None
}
/// Returns true if `path` exists as a non-symlink socket/file owned by the current effective UID.
#[cfg(unix)]
pub fn unix_socket_owned_by_self(path: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    fs::symlink_metadata(path).is_ok_and(|m| !m.file_type().is_symlink() && m.uid() == unsafe { libc::geteuid() })
}
#[cfg(not(windows))]
fn read_local_key(path: &Path) -> Result<Option<[u8; 32]>, StorageError> {
    let Some(raw) = read_bounded_regular_file_if_present(path, 32, "local secret master key")? else {
        return Ok(None);
    };
    Zeroizing::new(raw).as_slice().try_into().map(Some)
        .map_err(|_| StorageError::Crypto("local secret master key has invalid length".into()))
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn cleanup_matching_legacy_key(legacy_path: &Path, key: &[u8; 32]) {
    // This key can protect several wallets. Only unlink the file we compared to
    // the keyring readback. Wiping before unlink could leave a zero key on disk.
    use std::os::unix::fs::FileExt;
    let Ok(Some(mut file)) = open_verified_regular_file(legacy_path, FileAccess::WriteForRemoval, "local secret master key") else {
        return;
    };
    let mut raw = Zeroizing::new([0u8; 32]);
    if file.metadata().is_ok_and(|m| m.len() == 32)
        && file.read_exact(&mut *raw).is_ok()
        && crate::state::constant_time_eq(&*raw, key)
        && let Ok(wipe) = file.try_clone()
        && remove_verified_file(legacy_path, file).is_ok()
    {
        if let Some(dir) = legacy_path.parent() {
            master_key_cache::evict_local_key_for_dir(dir);
        }
        let _ = wipe.write_all_at(&[0u8; 32], 0);
        let _ = wipe.sync_all();
    }
}

#[cfg(target_os = "linux")]
fn read_legacy_or_generate_key(legacy_path: &Path) -> Result<Zeroizing<[u8; 32]>, StorageError> {
    if let Some(key) = read_local_key(legacy_path)? {
        return Ok(Zeroizing::new(key));
    }
    let mut key = Zeroizing::new([0u8; 32]);
    OsRng.fill_bytes(&mut *key);
    Ok(key)
}
#[cfg(target_os = "macos")]
mod macos_keychain_impl {
    use std::io::Write;
    use std::path::{Path, PathBuf};
    use std::process::{Command, Stdio};
    use chacha20poly1305::aead::OsRng;
    use rand::RngCore;
    use zeroize::Zeroizing;
    use super::{
        StorageError, cleanup_matching_legacy_key, decode_hex_key_32, key_dir_fingerprint,
        master_key_cache, read_local_key, with_file_lock,
    };

    const SERVICE: &str = "sh.regents.cloak.secret-store";
    // security(1) returns the low byte of the Keychain OSStatus.
    const ITEM_NOT_FOUND: i32 = -25300i32 & 0xff;

    fn custom_keychain() -> Option<PathBuf> { std::env::var_os("CLOAK_MACOS_KEYCHAIN_PATH").filter(|v| !v.is_empty()).map(PathBuf::from) }
    pub(super) fn is_temp_dir(dir: &Path) -> bool { let tmp = std::env::temp_dir(); let tmp_canon = tmp.canonicalize().unwrap_or_else(|_| tmp.clone());
        let dir_canon = dir.canonicalize().unwrap_or_else(|_| dir.to_path_buf());
        dir.starts_with(&tmp) || dir_canon.starts_with(&tmp_canon) || dir.starts_with("/tmp") || dir_canon.starts_with("/private/tmp") }
    pub fn is_available(key_dir: Option<&Path>) -> bool { if std::env::var_os("CLOAK_DISABLE_MACOS_KEYCHAIN").is_some() || std::env::var("CLOAK_DEV_NO_KEYCHAIN").ok().as_deref() == Some("1") { return false; }
        // Never touch the developer's live login Keychain during tests or temp-dir operations unless a test keychain is provided.
        if custom_keychain().is_none() && (cfg!(test) || key_dir.is_some_and(is_temp_dir)) { return false; } Path::new("/usr/bin/security").is_file() }
    fn find_keychain_key(account: &str, kc: Option<&PathBuf>) -> Result<Option<[u8; 32]>, StorageError> {
        let mut find = Command::new("/usr/bin/security");
        find.args(["find-generic-password", "-s", SERVICE, "-a", account, "-w"]);
        if let Some(p) = kc {
            find.arg(p);
        }
        let out = find.output()?;
        let bytes = Zeroizing::new(out.stdout);
        match out.status.code() {
            Some(0) => decode_hex_key_32(&bytes).map(Some)
                .ok_or_else(|| StorageError::Crypto("The stored Keychain key is unreadable.".into())),
            Some(ITEM_NOT_FOUND) => Ok(None),
            _ => Err(StorageError::Crypto("Unlock Keychain and allow Cloak access, then try again.".into())),
        }
    }

    fn store_keychain_key(account: &str, kc: Option<&PathBuf>, key: &[u8; 32]) -> Result<(), StorageError> {
        let key_hex = Zeroizing::new(hex::encode(key));
        // Pass secret via `security -i` stdin (never argv) and restrict ACL with `-T /usr/bin/security`.
        let kc_arg = match kc {
            Some(path) => {
                let path = path.to_str().filter(|s| !s.contains(['\n', '\r']))
                    .ok_or_else(|| StorageError::Crypto("Invalid Keychain path.".into()))?;
                format!(" \"{}\"", path.replace('\\', "\\\\").replace('"', "\\\""))
            }
            None => String::new(),
        };
        // Never update a matching item, even if two processes race to create it.
        let line = Zeroizing::new(format!(
            "add-generic-password -s {SERVICE} -a {account} -w {} -T /usr/bin/security{kc_arg}\n",
            key_hex.as_str()
        ));
        let mut child = Command::new("/usr/bin/security").arg("-i")
            .stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()).spawn()?;
        let written = child.stdin.take().expect("piped stdin").write_all(line.as_bytes());
        let status = child.wait()?;
        written?;
        if !status.success() {
            return Err(StorageError::Crypto("Cloak couldn’t save the key in Keychain.".into()));
        }
        let verified = find_keychain_key(account, kc)?.map(Zeroizing::new);
        if !verified.is_some_and(|saved| crate::state::constant_time_eq(&*saved, key)) {
            return Err(StorageError::Crypto("Cloak couldn’t verify the saved Keychain key.".into()));
        }
        Ok(())
    }

    pub(super) fn load_master_key_checked(
        key_dir: &Path,
        create: bool,
        allow_cache: bool,
    ) -> Result<master_key_cache::ResolvedMasterKey, StorageError> {
        let kc = custom_keychain();
        load_master_key_in_checked(key_dir, create, kc.as_ref(), allow_cache)
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub(super) fn load_master_key_in(
        key_dir: &Path,
        create: bool,
        kc: Option<&PathBuf>,
    ) -> Result<[u8; 32], StorageError> {
        load_master_key_in_checked(key_dir, create, kc, true).map(|r| *r.key)
    }

    fn load_master_key_in_checked(
        key_dir: &Path,
        create: bool,
        kc: Option<&PathBuf>,
        allow_cache: bool,
    ) -> Result<master_key_cache::ResolvedMasterKey, StorageError> {
        master_key_cache::get_or_load_keyring(
            key_dir,
            kc.map(PathBuf::as_path),
            master_key_cache::MasterKeySlot::MacosKeychain,
            allow_cache,
            || load_master_key_in_uncached(key_dir, create, kc),
        )
    }

    fn load_master_key_in_uncached(key_dir: &Path, create: bool, kc: Option<&PathBuf>) -> Result<[u8; 32], StorageError> {
        let account = key_dir_fingerprint(key_dir, create);
        let legacy_path = key_dir.join(".cloak-secret-key");
        if let Some(key) = find_keychain_key(&account, kc)? {
            if legacy_path.try_exists()? {
                with_file_lock::<_, StorageError>(&legacy_path, || {
                    cleanup_matching_legacy_key(&legacy_path, &key);
                    Ok(())
                })?;
            }
            return Ok(key);
        }
        with_file_lock(&legacy_path, || {
            // A different writer may have migrated or created the item while we waited.
            if let Some(key) = find_keychain_key(&account, kc)? {
                cleanup_matching_legacy_key(&legacy_path, &key);
                return Ok(key);
            }
            let mut key = Zeroizing::new([0u8; 32]);
            if let Some(old) = read_local_key(&legacy_path)? {
                *key = old;
            } else if create {
                OsRng.fill_bytes(&mut *key);
            } else {
                return Err(StorageError::Crypto("macOS Keychain master key not found".into()));
            }
            store_keychain_key(&account, kc, &key)?;
            cleanup_matching_legacy_key(&legacy_path, &key);
            Ok(*key)
        })
    }
}
#[cfg(any(all(target_os = "linux", not(feature = "linux-keyring")), test))]
fn parse_gdbus_locked_property(stdout: &str) -> Option<bool> {
    let lower = stdout.to_ascii_lowercase();
    if lower.contains("false") { Some(false) } else if lower.contains("true") { Some(true) } else { None }
}
#[cfg(any(all(target_os = "linux", not(feature = "linux-keyring")), test))]
fn ensure_secret_service_unlocked_for_create(locked_state: Option<bool>) -> Result<(), StorageError> {
    match locked_state {
        Some(false) => Ok(()),
        Some(true) | None => Err(StorageError::Crypto(
            "Linux Secret Service keyring is locked or unavailable; unlock GNOME Keyring or KWallet before creating a new master key.".into(),
        )),
    }
}
#[cfg(any(all(target_os = "linux", not(feature = "linux-keyring")), test))]
fn classify_secret_tool_lookup(code: Option<i32>, stdout: &[u8], stderr: &str) -> Result<Option<[u8; 32]>, StorageError> {
    if code == Some(0) {
        return decode_secret_service_master_key(stdout).map(Some).ok_or_else(|| {
            StorageError::Crypto("Linux Secret Service returned an unreadable Cloak master key; refusing to overwrite it.".into())
        });
    }
    let err = stderr.trim();
    if code == Some(1) && err.is_empty() && stdout.is_empty() { return Ok(None); }
    Err(StorageError::Crypto(format!(
        "Linux Secret Service lookup failed (keyring may be locked): {}",
        if err.is_empty() { format!("exit {code:?}") } else { err.into() }
    )))
}
#[cfg(all(target_os = "linux", not(feature = "linux-keyring")))]
mod linux_secret_tool_impl {
    use std::io::{Read, Write};
    use std::path::{Path, PathBuf};
    use std::process::{Command, Output, Stdio};
    use std::time::{Duration, Instant};
    use zeroize::Zeroizing;
    use super::{
        StorageError, classify_secret_tool_lookup, cleanup_matching_legacy_key, configure_child_death_signal,
        ensure_secret_service_unlocked_for_create, key_dir_fingerprint, parse_gdbus_locked_property,
        read_legacy_or_generate_key,
    };
    const APP_ID: &str = "sh.regents.cloak";
    const PROBE_TIMEOUT: Duration = Duration::from_secs(2);
    const OP_TIMEOUT: Duration = Duration::from_secs(15);
    fn secret_tool_bin() -> Option<PathBuf> {
        ["/usr/bin/secret-tool", "/bin/secret-tool", "/usr/local/bin/secret-tool"].into_iter().map(PathBuf::from).find(|p| p.is_file())
    }
    fn run_bounded_cmd(mut cmd: Command, stdin_bytes: Option<&[u8]>, limit: Duration) -> Result<Output, StorageError> {
        cmd.stdin(if stdin_bytes.is_some() { Stdio::piped() } else { Stdio::null() }).stdout(Stdio::piped()).stderr(Stdio::piped());
        configure_child_death_signal(&mut cmd);
        let mut child = cmd.spawn().map_err(|e| StorageError::Crypto(format!("secret-tool spawn failed: {e}")))?;
        if let Some(input) = stdin_bytes && let Some(mut stdin) = child.stdin.take() {
            stdin.write_all(input).map_err(|e| StorageError::Crypto(format!("secret-tool stdin write: {e}")))?;
        }
        let deadline = Instant::now() + limit;
        let status = loop {
            match child.try_wait().map_err(|e| StorageError::Crypto(format!("secret-tool wait: {e}")))? {
                Some(st) => break st,
                None if Instant::now() >= deadline => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(StorageError::Crypto(
                        "Linux Secret Service timed out; unlock your desktop keyring (GNOME Keyring / KWallet) and try again.".into(),
                    ));
                }
                None => std::thread::sleep(Duration::from_millis(20)),
            }
        };
        let (mut stdout, mut stderr) = (Vec::new(), Vec::new());
        if let Some(mut out) = child.stdout.take() { let _ = out.read_to_end(&mut stdout); }
        if let Some(mut err) = child.stderr.take() { let _ = err.read_to_end(&mut stderr); }
        Ok(Output { status, stdout, stderr })
    }
    fn default_collection_locked() -> Option<bool> {
        if !Path::new("/usr/bin/gdbus").is_file() { return None; }
        let mut cmd = Command::new("/usr/bin/gdbus");
        cmd.args(["call", "--session", "--dest", "org.freedesktop.secrets", "--object-path", "/org/freedesktop/secrets/aliases/default", "--method", "org.freedesktop.DBus.Properties.Get", "org.freedesktop.Secret.Collection", "Locked"]);
        let out = run_bounded_cmd(cmd, None, PROBE_TIMEOUT).ok()?;
        out.status.success().then(|| parse_gdbus_locked_property(&String::from_utf8_lossy(&out.stdout))).flatten()
    }
    pub fn probe_available() -> bool {
        if std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_none() { return false; }
        let Some(bin) = secret_tool_bin() else { return false; };
        if Path::new("/usr/bin/gdbus").is_file() {
            return default_collection_locked() == Some(false);
        }
        let mut cmd = Command::new(bin);
        cmd.args(["search", "application", APP_ID, "purpose", "__cloak_probe__"]);
        run_bounded_cmd(cmd, None, PROBE_TIMEOUT).is_ok_and(|o| o.status.success())
    }
    fn lookup(bin: &Path, id: &str) -> Result<Option<[u8; 32]>, StorageError> {
        let mut cmd = Command::new(bin);
        cmd.args(["lookup", "application", APP_ID, "purpose", "master-key", "store_id", id]);
        let out = run_bounded_cmd(cmd, None, OP_TIMEOUT)?;
        classify_secret_tool_lookup(out.status.code(), &out.stdout, &String::from_utf8_lossy(&out.stderr))
    }
    fn store(bin: &Path, id: &str, key: &[u8; 32]) -> Result<(), StorageError> {
        let key_hex = Zeroizing::new(hex::encode(key));
        let mut cmd = Command::new(bin);
        cmd.args(["store", "--label=Regents Cloak Master Key", "application", APP_ID, "purpose", "master-key", "store_id", id]);
        let out = run_bounded_cmd(cmd, Some(key_hex.as_bytes()), OP_TIMEOUT)?;
        if !out.status.success() { return Err(StorageError::Crypto(format!("secret-tool store failed: {}", String::from_utf8_lossy(&out.stderr).trim()))); }
        Ok(())
    }
    pub fn load_master_key(key_dir: &Path, create: bool) -> Result<[u8; 32], StorageError> {
        if std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_none() {
            return Err(StorageError::Crypto("Freedesktop Secret Service (org.freedesktop.secrets) is unavailable in this session; unlock your keyring or use a passphrase.".into()));
        }
        let bin = secret_tool_bin().ok_or_else(|| StorageError::Crypto("secret-tool unavailable; install libsecret-tools or use a passphrase.".into()))?;
        let (id, legacy_path) = (key_dir_fingerprint(key_dir, create), key_dir.join(".cloak-secret-key"));
        if let Some(key) = lookup(&bin, &id)? { cleanup_matching_legacy_key(&legacy_path, &key); return Ok(key); }
        if !create {
            return Err(StorageError::Crypto(
                "Linux Secret Service master key not found in the unlocked keyring; unlock the keyring holding your Cloak master key or restore from a .cloakvault backup.".into(),
            ));
        }
        ensure_secret_service_unlocked_for_create(default_collection_locked())?;
        let key = read_legacy_or_generate_key(&legacy_path)?;
        store(&bin, &id, &key)?;
        let saved = lookup(&bin, &id)?.map(Zeroizing::new);
        if !saved.is_some_and(|rb| crate::state::constant_time_eq(&*rb, &*key)) {
            return Err(StorageError::Crypto("Could not verify the saved Linux keyring key.".into()));
        }
        cleanup_matching_legacy_key(&legacy_path, &key);
        Ok(*key)
    }
}
#[cfg(all(target_os = "linux", feature = "linux-keyring"))]
mod linux_keyring_impl {
    use std::path::Path;
    use std::time::Duration;
    use zeroize::Zeroizing;
    use super::{
        StorageError, cleanup_matching_legacy_key, decode_secret_service_master_key, key_dir_fingerprint, read_legacy_or_generate_key,
    };
    const APP_ID: &str = "sh.regents.cloak";
    const PROBE_TIMEOUT: Duration = Duration::from_secs(2);
    const OP_TIMEOUT: Duration = Duration::from_secs(20);
    fn run_async<T: Send + 'static, F: std::future::Future<Output = Result<T, StorageError>> + Send + 'static>(limit: Duration, fut: F) -> Result<T, StorageError> {
        std::thread::spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|e| StorageError::Crypto(format!("keyring runtime failed: {e}")))?;
            rt.block_on(async move {
                tokio::time::timeout(limit, fut).await.map_err(|_| {
                    StorageError::Crypto("Freedesktop Secret Service timed out; unlock your desktop keyring (GNOME Keyring / KWallet) and try again.".into())
                })?
            })
        }).join().map_err(|_| StorageError::Crypto("keyring worker thread panicked".into()))?
    }
    async fn open_unlocked_keyring() -> Result<oo7::Keyring, StorageError> {
        let kr = oo7::Keyring::new().await.map_err(|e| StorageError::Crypto(format!("Secret Service unavailable: {e}")))?;
        kr.unlock().await.map_err(|e| StorageError::Crypto(format!("Secret Service unlock failed (keyring may be locked or prompt dismissed): {e}")))?;
        let locked = match &kr {
            oo7::Keyring::DBus(col) => col.is_locked().await.unwrap_or(true),
            oo7::Keyring::File(_) => false,
        };
        if locked {
            return Err(StorageError::Crypto("Linux Secret Service keyring is locked; unlock GNOME Keyring or KWallet and try again.".into()));
        }
        Ok(kr)
    }
    pub fn probe_available() -> bool {
        if std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_none() { return false; }
        run_async(PROBE_TIMEOUT, async {
            let kr = oo7::Keyring::new().await.map_err(|e| StorageError::Crypto(e.to_string()))?;
            let unlocked = match &kr {
                oo7::Keyring::DBus(col) => !col.is_locked().await.unwrap_or(true),
                oo7::Keyring::File(_) => true,
            };
            Ok(unlocked)
        }).unwrap_or(false)
    }
    pub fn load_master_key(key_dir: &Path, create: bool) -> Result<[u8; 32], StorageError> {
        if std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_none() {
            return Err(StorageError::Crypto("Freedesktop Secret Service (org.freedesktop.secrets) is unavailable in this session; unlock your keyring or use a passphrase.".into()));
        }
        let (id, legacy_path) = (key_dir_fingerprint(key_dir, create), key_dir.join(".cloak-secret-key"));
        run_async(OP_TIMEOUT, async move {
            let kr = open_unlocked_keyring().await?;
            let attrs: Vec<(String, String)> = vec![("application".into(), APP_ID.into()), ("purpose".into(), "master-key".into()), ("store_id".into(), id)];
            if let Some(key) = lookup(&kr, &attrs).await? {
                cleanup_matching_legacy_key(&legacy_path, &key);
                return Ok(key);
            }
            if !create {
                return Err(StorageError::Crypto(
                    "Linux Secret Service master key not found in the unlocked keyring; unlock the keyring holding your Cloak master key or restore from a .cloakvault backup.".into(),
                ));
            }
            let key = read_legacy_or_generate_key(&legacy_path)?;
            let key_hex = Zeroizing::new(hex::encode(*key));
            kr.create_item("Regents Cloak Master Key", &attrs, key_hex.as_bytes(), false).await
                .map_err(|e| StorageError::Crypto(format!("Secret Service write failed: {e}")))?;
            let saved = lookup(&kr, &attrs).await?.map(Zeroizing::new);
            if !saved.is_some_and(|rb| crate::state::constant_time_eq(&*rb, &*key)) {
                return Err(StorageError::Crypto("Could not verify the saved Linux keyring key.".into()));
            }
            cleanup_matching_legacy_key(&legacy_path, &key);
            Ok(*key)
        })
    }

    async fn lookup(kr: &oo7::Keyring, attrs: &impl oo7::AsAttributes) -> Result<Option<[u8; 32]>, StorageError> {
        let items = kr.search_items(attrs).await
            .map_err(|e| StorageError::Crypto(format!("Secret Service lookup failed: {e}")))?;
        let mut found: Option<Zeroizing<[u8; 32]>> = None;
        for item in items {
            let secret = item.secret().await
                .map_err(|e| StorageError::Crypto(format!("Secret Service read failed: {e}")))?;
            let key = decode_secret_service_master_key(secret.as_bytes()).map(Zeroizing::new)
                .ok_or_else(|| StorageError::Crypto("The Cloak master key in the Linux keyring is unreadable.".into()))?;
            if found.as_ref().is_some_and(|previous| !crate::state::constant_time_eq(&**previous, &*key)) {
                return Err(StorageError::Crypto("The Linux keyring has conflicting Cloak master keys.".into()));
            }
            found = Some(key);
        }
        Ok(found.map(|key| *key))
    }
}
#[cfg(windows)] pub(crate) use windows_impl::{current_user_sid_string, runs_as_this_account};
#[cfg(windows)]
mod windows_impl { use std::ffi::OsStr; use std::io; use std::os::windows::ffi::OsStrExt; use std::path::Path; use std::ptr;
    use windows_sys::Win32::Foundation::{CloseHandle, ERROR_SUCCESS, GENERIC_ALL, HANDLE, LocalFree}; use windows_sys::Win32::Security::Authorization::{
        ConvertSidToStringSidA, EXPLICIT_ACCESS_W, NO_MULTIPLE_TRUSTEE, SE_FILE_OBJECT, SET_ACCESS,
        SetEntriesInAclW, SetNamedSecurityInfoW, TRUSTEE_IS_SID, TRUSTEE_IS_USER, TRUSTEE_W, }; use windows_sys::Win32::Security::Cryptography::{
        CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData, }; use windows_sys::Win32::Security::{
        ACL, CONTAINER_INHERIT_ACE, CreateWellKnownSid, DACL_SECURITY_INFORMATION, EqualSid,
        GetTokenInformation, NO_INHERITANCE, OBJECT_INHERIT_ACE, PROTECTED_DACL_SECURITY_INFORMATION, SECURITY_MAX_SID_SIZE, TOKEN_QUERY, TOKEN_USER, TokenUser, WinLocalSystemSid,
    }; use windows_sys::Win32::Storage::FileSystem::{ FILE_GENERIC_EXECUTE, FILE_GENERIC_READ, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW, };
    use windows_sys::Win32::System::JobObjects::{ AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION,
        JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOB_OBJECT_UILIMIT_DESKTOP, JOB_OBJECT_UILIMIT_DISPLAYSETTINGS,
        JOB_OBJECT_UILIMIT_EXITWINDOWS, JOB_OBJECT_UILIMIT_GLOBALATOMS, JOB_OBJECT_UILIMIT_HANDLES,
        JOB_OBJECT_UILIMIT_READCLIPBOARD, JOB_OBJECT_UILIMIT_SYSTEMPARAMETERS, JOB_OBJECT_UILIMIT_WRITECLIPBOARD,
        JOBOBJECT_BASIC_UI_RESTRICTIONS, JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectBasicUIRestrictions, JobObjectExtendedLimitInformation, SetInformationJobObject, TerminateJobObject, };
    use windows_sys::Win32::System::Threading::{ GetCurrentProcess, OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SET_QUOTA, PROCESS_TERMINATE, };
    use zeroize::Zeroize; use super::StorageError;
    fn to_wide_null(s: &OsStr) -> Vec<u16> { s.encode_wide().chain(std::iter::once(0)).collect() }
    pub fn move_file_replace(src: &Path, dst: &Path) -> io::Result<()> { let (sw, dw) = (to_wide_null(src.as_os_str()), to_wide_null(dst.as_os_str()));
        if unsafe { MoveFileExW(sw.as_ptr(), dw.as_ptr(), MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH) } == 0 { Err(io::Error::last_os_error()) } else { Ok(()) } }
    pub fn set_owner_only_dacl(path: &Path, is_dir: bool) -> io::Result<()> { set_private_dacl(path, is_dir, false) } struct ProcessUser(Vec<usize>);
    impl ProcessUser {
        fn sid(&self) -> windows_sys::Win32::Security::PSID { unsafe { (*self.0.as_ptr().cast::<TOKEN_USER>()).User.Sid } } } struct HandleGuard(HANDLE);
    impl Drop for HandleGuard {
        fn drop(&mut self) { if !self.0.is_null() { unsafe { CloseHandle(self.0); } } } } struct LocalFreeGuard(*mut ACL);
    impl Drop for LocalFreeGuard {
        fn drop(&mut self) { if !self.0.is_null() { unsafe { LocalFree(self.0.cast()); } } } }
    fn process_user(process: HANDLE) -> io::Result<ProcessUser> { unsafe { let mut token: HANDLE = ptr::null_mut();
            if OpenProcessToken(process, TOKEN_QUERY, &mut token) == 0 { return Err(io::Error::last_os_error()); } let _guard = HandleGuard(token); let mut needed: u32 = 0;
            GetTokenInformation(token, TokenUser, ptr::null_mut(), 0, &mut needed); if needed == 0 { return Err(io::Error::last_os_error()); }
            let mut buf = vec![0usize; (needed as usize).div_ceil(size_of::<usize>())];
            if GetTokenInformation(token, TokenUser, buf.as_mut_ptr().cast(), needed, &mut needed) == 0 { return Err(io::Error::last_os_error()); } Ok(ProcessUser(buf)) } }
    pub(crate) fn runs_as_this_account(pid: u32) -> io::Result<bool> { let this = process_user(unsafe { GetCurrentProcess() })?;
        let proc = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) }; if proc.is_null() { return Err(io::Error::last_os_error()); } let _guard = HandleGuard(proc);
        Ok(unsafe { EqualSid(this.sid(), process_user(proc)?.sid()) } != 0) }
    pub(crate) fn current_user_sid_string() -> io::Result<String> { let user = process_user(unsafe { GetCurrentProcess() })?; unsafe { let mut text = ptr::null_mut();
            if ConvertSidToStringSidA(user.sid(), &mut text) == 0 { return Err(io::Error::last_os_error()); }
            let sid = std::ffi::CStr::from_ptr(text.cast()).to_string_lossy().into_owned(); LocalFree(text.cast()); Ok(sid) } }
    pub(super) fn set_private_dacl(path: &Path, is_dir: bool, hyperv_boot: bool) -> io::Result<()> { let user = process_user(unsafe { GetCurrentProcess() })?;
        let user_sid = user.sid(); unsafe { let ea = EXPLICIT_ACCESS_W { grfAccessPermissions: GENERIC_ALL, grfAccessMode: SET_ACCESS,
                grfInheritance: if is_dir { OBJECT_INHERIT_ACE | CONTAINER_INHERIT_ACE } else { NO_INHERITANCE }, Trustee: TRUSTEE_W { pMultipleTrustee: ptr::null_mut(),
                    MultipleTrusteeOperation: NO_MULTIPLE_TRUSTEE, TrusteeForm: TRUSTEE_IS_SID, TrusteeType: TRUSTEE_IS_USER, ptstrName: user_sid.cast(), }, };
            let (mut entries, mut count) = ([ea; 2], 1); let mut sys_sid = [0u32; SECURITY_MAX_SID_SIZE as usize / size_of::<u32>()]; if hyperv_boot {
                let (mut sz, sid) = (SECURITY_MAX_SID_SIZE, sys_sid.as_mut_ptr().cast());
                if CreateWellKnownSid(WinLocalSystemSid, ptr::null_mut(), sid, &mut sz) == 0 { return Err(io::Error::last_os_error()); }
                if EqualSid(user_sid, sid) == 0 { entries[1] = EXPLICIT_ACCESS_W { grfAccessPermissions: FILE_GENERIC_READ | FILE_GENERIC_EXECUTE,
                        Trustee: TRUSTEE_W { ptstrName: sid.cast(), ..ea.Trustee },..ea }; count = 2; } } let mut dacl: *mut ACL = ptr::null_mut();
            let status = SetEntriesInAclW(count, entries.as_ptr(), ptr::null(), &mut dacl); if status != ERROR_SUCCESS { return Err(io::Error::from_raw_os_error(status as i32)); }
            let _guard = LocalFreeGuard(dacl); let wide = to_wide_null(path.as_os_str()); let sec = SetNamedSecurityInfoW(
                wide.as_ptr(), SE_FILE_OBJECT, DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION, ptr::null_mut(), ptr::null_mut(), dacl, ptr::null_mut(),);
            if sec != ERROR_SUCCESS { Err(io::Error::from_raw_os_error(sec as i32)) } else { Ok(()) } } }
    fn make_blob(buf: &mut [u8], label: &str) -> Result<CRYPT_INTEGER_BLOB, StorageError> {
        let len = u32::try_from(buf.len()).map_err(|_| StorageError::Crypto(format!("{label} exceeds DPAPI limit")))?;
        Ok(CRYPT_INTEGER_BLOB { cbData: len, pbData: if buf.is_empty() { ptr::null_mut() } else { buf.as_mut_ptr() } }) }
    fn dpapi_call(input: &[u8], entropy: &[u8], protect: bool) -> Result<Vec<u8>, StorageError> { let (mut in_copy, mut ent_copy) = (input.to_vec(), entropy.to_vec());
        let data_in = make_blob(&mut in_copy, if protect { "plaintext" } else { "ciphertext" })?; let ent_blob = make_blob(&mut ent_copy, "entropy")?;
        let ent_ptr = if ent_copy.is_empty() { ptr::null() } else { &ent_blob as *const _ }; let mut data_out = CRYPT_INTEGER_BLOB { cbData: 0, pbData: ptr::null_mut() };
        let ok = unsafe { if protect { CryptProtectData(&data_in, ptr::null(), ent_ptr, ptr::null(), ptr::null(), CRYPTPROTECT_UI_FORBIDDEN, &mut data_out) } else {
                CryptUnprotectData(&data_in, ptr::null_mut(), ent_ptr, ptr::null(), ptr::null(), CRYPTPROTECT_UI_FORBIDDEN, &mut data_out) } }; if protect { in_copy.zeroize(); }
        ent_copy.zeroize(); if ok == 0 { let op = if protect { "CryptProtectData" } else { "CryptUnprotectData" };
            return Err(StorageError::Crypto(format!("DPAPI {op} failed: {}", io::Error::last_os_error()))); } Ok(unsafe {
            let slice = std::slice::from_raw_parts_mut(data_out.pbData, data_out.cbData as usize); let vec = slice.to_vec(); if !protect { slice.zeroize(); }
            LocalFree(data_out.pbData.cast()); vec }) }
    pub fn dpapi_protect(plaintext: &[u8], entropy: &[u8]) -> Result<Vec<u8>, StorageError> { dpapi_call(plaintext, entropy, true) }
    pub fn dpapi_unprotect(ciphertext: &[u8], entropy: &[u8]) -> Result<Vec<u8>, StorageError> { dpapi_call(ciphertext, entropy, false) }
    pub struct WinJobHandle(pub HANDLE); unsafe impl Send for WinJobHandle {} unsafe impl Sync for WinJobHandle {}
    impl Drop for WinJobHandle {
        fn drop(&mut self) { if !self.0.is_null() { unsafe { CloseHandle(self.0); } self.0 = ptr::null_mut(); } } }
    pub const WORKER_JOB_LIMIT_FLAGS: u32 = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION;
    pub const WORKER_JOB_UI_RESTRICTIONS: u32 = JOB_OBJECT_UILIMIT_DESKTOP | JOB_OBJECT_UILIMIT_DISPLAYSETTINGS
        | JOB_OBJECT_UILIMIT_EXITWINDOWS | JOB_OBJECT_UILIMIT_GLOBALATOMS | JOB_OBJECT_UILIMIT_HANDLES
        | JOB_OBJECT_UILIMIT_READCLIPBOARD | JOB_OBJECT_UILIMIT_SYSTEMPARAMETERS | JOB_OBJECT_UILIMIT_WRITECLIPBOARD;
    fn set_job_info<T>(job: HANDLE, class: i32, val: &T) -> io::Result<()> {
        if unsafe { SetInformationJobObject(job, class, (val as *const T).cast(), size_of::<T>() as u32) } == 0 { Err(io::Error::last_os_error()) } else { Ok(()) } }
    pub fn create_kill_on_close_job() -> io::Result<WinJobHandle> { let job = unsafe { CreateJobObjectW(ptr::null(), ptr::null()) };
        if job.is_null() { return Err(io::Error::last_os_error()); } let handle = WinJobHandle(job);
        let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() }; info.BasicLimitInformation.LimitFlags = WORKER_JOB_LIMIT_FLAGS;
        set_job_info(handle.0, JobObjectExtendedLimitInformation, &info)?;
        set_job_info(handle.0, JobObjectBasicUIRestrictions, &JOBOBJECT_BASIC_UI_RESTRICTIONS { UIRestrictionsClass: WORKER_JOB_UI_RESTRICTIONS })?; Ok(handle) }
    #[cfg(test)]
    pub fn query_job_restrictions(job: &WinJobHandle) -> io::Result<(u32, u32)> { use windows_sys::Win32::System::JobObjects::QueryInformationJobObject;
        fn query<T>(job: HANDLE, class: i32) -> io::Result<T> { let mut val: T = unsafe { std::mem::zeroed() };
            if unsafe { QueryInformationJobObject(job, class, (&mut val as *mut T).cast(), size_of::<T>() as u32, ptr::null_mut()) } == 0 { Err(io::Error::last_os_error())
            } else { Ok(val) } } let info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = query(job.0, JobObjectExtendedLimitInformation)?;
        let ui: JOBOBJECT_BASIC_UI_RESTRICTIONS = query(job.0, JobObjectBasicUIRestrictions)?; Ok((info.BasicLimitInformation.LimitFlags, ui.UIRestrictionsClass)) }
    pub fn assign_pid_to_job(job: &WinJobHandle, pid: u32) -> io::Result<()> { let proc = unsafe { OpenProcess(PROCESS_SET_QUOTA | PROCESS_TERMINATE, 0, pid) };
        if proc.is_null() { return Err(io::Error::last_os_error()); } let _guard = HandleGuard(proc);
        if unsafe { AssignProcessToJobObject(job.0, proc) } == 0 { Err(io::Error::last_os_error()) } else { Ok(()) } }
    pub fn terminate_job(job: &WinJobHandle) { if !job.0.is_null() { unsafe { let _ = TerminateJobObject(job.0, 1); } } } }
/// A process's program and arguments, as `Command` holds them.
pub fn command_line(cmd: &std::process::Command) -> Vec<String> { std::iter::once(cmd.get_program()).chain(cmd.get_args()).map(|w| w.to_string_lossy().into_owned()).collect() }
pub const fn worker_sandbox_posture_summary() -> &'static str {
    #[cfg(windows)] { "Win32 AppContainer (zero-network & scoped-P2P SID isolation) + Job Object (KILL_ON_JOB_CLOSE + 8 UI limits)" }
    #[cfg(target_os = "linux")] { "PR_SET_PDEATHSIG(SIGKILL) + PR_SET_NO_NEW_PRIVS + process-group teardown (+ bubblewrap/Landlock where enabled)" }
    #[cfg(all(not(windows), not(target_os = "linux")))] { "Explicit process supervision + kill-on-drop" } }
#[cfg(target_os = "linux")] std::thread_local! { static IS_PERSISTENT_CHILD_SPAWNER: std::cell::Cell<bool> = const { std::cell::Cell::new(false) }; }
/// Configures Linux child process death signal (`PR_SET_PDEATHSIG`), `PR_SET_NO_NEW_PRIVS`, and `setpgid`.
/// On Linux, `PR_SET_PDEATHSIG` tracks the *spawning thread* (`LNX-1`), so it is only armed when called
/// from the main thread (`gettid == getpid`) or via [`spawn_managed_child`]; ephemeral worker threads
/// still receive `setpgid(0, 0)` + `PR_SET_NO_NEW_PRIVS` and rely on `ProcessJobObject`.
pub fn configure_child_death_signal(cmd: &mut Command) {
    #[cfg(target_os = "linux")] { use std::os::unix::process::CommandExt; let parent_pid = unsafe { libc::getpid() };
        let parent_tid = unsafe { libc::syscall(libc::SYS_gettid) as libc::pid_t }; let arm_pdeathsig = parent_tid == parent_pid || IS_PERSISTENT_CHILD_SPAWNER.with(|c| c.get());
        unsafe { cmd.pre_exec(move || { let _ = libc::setpgid(0, 0);
                if libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1 as libc::c_ulong, 0 as libc::c_ulong, 0 as libc::c_ulong, 0 as libc::c_ulong) != 0 {
                    return Err(io::Error::last_os_error()); }
                if arm_pdeathsig { if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL as libc::c_ulong, 0 as libc::c_ulong, 0 as libc::c_ulong, 0 as libc::c_ulong) != 0 {
                        return Err(io::Error::last_os_error()); }
                    if libc::getppid() != parent_pid { libc::_exit(128 + libc::SIGKILL); } } Ok(()) }); } }
    #[cfg(not(target_os = "linux"))] let _ = cmd; }
/// Spawns a managed child process with `configure_child_death_signal`. On Linux, routes spawning through
/// a single process-lifetime thread so `PR_SET_PDEATHSIG(SIGKILL)` never fires prematurely when a
/// short-lived Tokio blocking/worker thread exits (`LNX-1`).
pub fn spawn_managed_child(cmd: Command) -> io::Result<std::process::Child> {
    #[cfg(target_os = "linux")] { use std::sync::{LazyLock, mpsc}; type Req = (Command, mpsc::SyncSender<io::Result<std::process::Child>>);
        static SPAWNER: LazyLock<mpsc::Sender<Req>> = LazyLock::new(|| { let (tx, rx) = mpsc::channel::<Req>();
            std::thread::Builder::new().name("cloak-child-spawner".into()).spawn(move || { IS_PERSISTENT_CHILD_SPAWNER.with(|c| c.set(true));
                while let Ok((mut c, reply)) = rx.recv() { configure_child_death_signal(&mut c); let _ = reply.send(c.spawn()); } }).expect("spawn cloak-child-spawner thread"); tx
        }); let (rtx, rrx) = mpsc::sync_channel(1); SPAWNER.send((cmd, rtx)).map_err(|_| io::Error::other("cloak-child-spawner stopped"))?;
        rrx.recv().map_err(|_| io::Error::other("cloak-child-spawner dropped reply"))? }
    #[cfg(not(target_os = "linux"))] { let mut cmd = cmd; configure_child_death_signal(&mut cmd); cmd.spawn() } }
/// Cross-platform child-process lifetime guard.
pub struct ProcessJobObject {
    #[cfg(windows)] inner: windows_impl::WinJobHandle,
    #[cfg(target_os = "linux")] pids: std::sync::Mutex<Vec<u32>>, }
impl std::fmt::Debug for ProcessJobObject {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { f.debug_struct("ProcessJobObject").finish() } }
impl ProcessJobObject {
    pub fn new_kill_on_close() -> io::Result<Self> {
        #[cfg(windows)] { Ok(Self { inner: windows_impl::create_kill_on_close_job()? }) }
        #[cfg(target_os = "linux")] { Ok(Self { pids: std::sync::Mutex::new(Vec::new()) }) }
        #[cfg(all(not(windows), not(target_os = "linux")))] { Ok(Self {}) } }
    pub fn assign_pid(&self, pid: u32) -> io::Result<()> {
        if pid <= 1 || pid == std::process::id() {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, format!("refusing to track self or unsafe PID {pid}")));
        }
        #[cfg(windows)] { windows_impl::assign_pid_to_job(&self.inner, pid) }
        #[cfg(target_os = "linux")] { if pid > i32::MAX as u32 { return Err(io::Error::new(io::ErrorKind::InvalidInput, format!("refusing to track unsafe PID {pid}")));
            } let mut g = self.pids.lock().unwrap_or_else(|e| e.into_inner()); if !g.contains(&pid) { g.push(pid); } Ok(()) }
        #[cfg(all(not(windows), not(target_os = "linux")))] { let _ = pid; Ok(()) } }
    pub fn disarm(&self) {
        #[cfg(target_os = "linux")] { self.pids.lock().unwrap_or_else(|e| e.into_inner()).clear(); } }
    pub fn terminate_all(&self) {
        #[cfg(windows)] { windows_impl::terminate_job(&self.inner); }
        #[cfg(target_os = "linux")] { let pids = std::mem::take(&mut *self.pids.lock().unwrap_or_else(|e| e.into_inner()));
            for pid in pids.into_iter().filter(|&p| p > 1 && p <= i32::MAX as u32) { let raw = pid as libc::pid_t;
                unsafe { let _ = libc::kill(-raw, libc::SIGKILL); let _ = libc::kill(raw, libc::SIGKILL); } } } }
    pub fn attach_pid(pid: u32) -> io::Result<Self> { let job = Self::new_kill_on_close()?; job.assign_pid(pid)?; Ok(job) } }
#[cfg(target_os = "linux")]
impl Drop for ProcessJobObject {
    fn drop(&mut self) { self.terminate_all(); } }
#[cfg(test)]
mod tests { use super::*;
    #[test]
    fn atomic_owner_only_write_and_permissions() { let dir = tempfile::tempdir().unwrap(); let target = dir.path().join("nested").join("config.json");
        write_owner_only_atomically(&target, br#"{"ok":true}"#).unwrap(); assert_eq!(fs::read(&target).unwrap(), br#"{"ok":true}"#);
        write_owner_only_atomically(&target, br#"{"ok":2}"#).unwrap(); assert_eq!(fs::read(&target).unwrap(), br#"{"ok":2}"#);
        #[cfg(unix)] { use std::os::unix::fs::PermissionsExt; let mode = |p: &Path| fs::metadata(p).unwrap().permissions().mode() & 0o777;
            assert_eq!((mode(target.parent().unwrap()), mode(&target)), (0o700, 0o600)); } }
    #[test]
    fn secret_store_roundtrip_and_entropy_binding() { let dir = tempfile::tempdir().unwrap(); let store = SecretStore::new(dir.path());
        let (secret, entropy) = (b"cloak-test-secret-material-1234", b"regents-cloak-v1"); let sealed = store.protect(secret, entropy).unwrap(); assert_ne!(sealed, secret);
        assert_eq!(store.unprotect(&sealed, entropy).unwrap(), secret); assert!(store.unprotect(&sealed, b"wrong-entropy").is_err()); }
    #[test]
    fn secret_backing_reports_honestly_and_supports_passphrase_and_migration() { let dir = tempfile::tempdir().unwrap();
        let (entropy, payload) = (b"cloak-backing-test", b"sensitive-key-material-0x1234");
        assert!(SecretBacking::WindowsDpapi.is_os_managed() && SecretBacking::MacosKeychain.is_os_managed() && SecretBacking::SecretService.is_os_managed());
        assert_eq!(SecretBacking::MacosKeychain.label(), "macOS Keychain");
        assert!(!SecretBacking::LocalKeyFile.is_os_managed() && !SecretBacking::PassphraseDerived.is_os_managed());
        let local = SecretStore::with_local_key_file(dir.path());
        #[cfg(windows)] assert_eq!(local.backing(), SecretBacking::WindowsDpapi);
        #[cfg(not(windows))] assert_eq!(local.backing(), SecretBacking::LocalKeyFile); let sealed_v1 = local.protect(payload, entropy).unwrap();
        #[cfg(not(windows))] assert!(sealed_v1.starts_with(b"CLKSEC01")); assert_eq!(SecretStore::new(dir.path()).unprotect(&sealed_v1, entropy).unwrap(), payload);
        assert_eq!((SecretStore::envelope_backing(&sealed_v1), local.backing_status().degraded_fallback), (Some(local.backing()), !local.backing().is_os_managed()));
        assert!(SecretStore::with_passphrase(dir.path(), "short").is_err());
        let pass = SecretStore::with_passphrase_rounds(dir.path(), "correct-horse-battery-staple", SecretStore::MIN_PASSPHRASE_ROUNDS).unwrap();
        #[cfg(windows)] assert_eq!(pass.backing(), SecretBacking::WindowsDpapi);
        #[cfg(not(windows))] { assert!(pass.backing() == SecretBacking::PassphraseDerived && !pass.backing().is_os_managed());
            let sealed_v3 = pass.protect(payload, entropy).unwrap(); assert!(sealed_v3.starts_with(b"CLKSEC03")); assert_eq!(pass.unprotect(&sealed_v3, entropy).unwrap(), payload);
            assert!(pass.unprotect(&sealed_v3, b"wrong-aad").is_err());
            let wrong = SecretStore::with_passphrase_rounds(dir.path(), "different-valid-passphrase-99", SecretStore::MIN_PASSPHRASE_ROUNDS).unwrap();
            assert!(wrong.unprotect(&sealed_v3, entropy).is_err() && local.unprotect(&sealed_v3, entropy).is_err()); if !SecretStore::is_secret_service_available() {
                let strict = SecretStore::with_required_secret_service(dir.path()); assert_eq!(strict.backing(), SecretBacking::SecretService);
                assert!(strict.protect(payload, entropy).is_err()); } } }
    #[test]
    fn default_xdg_dirs_and_child_death_signal_helper() {
        assert!(!default_data_dir().as_os_str().is_empty() && !default_config_dir().as_os_str().is_empty() && !default_runtime_dir().as_os_str().is_empty());
        let mut cmd = Command::new("true"); configure_child_death_signal(&mut cmd); let mut child = spawn_managed_child(Command::new("true")).unwrap();
        assert!(child.wait().unwrap().success()); let dir = tempfile::tempdir().unwrap(); write_owner_only_atomically(&dir.path().join("credentials.enc"), b"keep").unwrap();
        write_owner_only_atomically(&dir.path().join("config.json"), b"drop").unwrap(); purge_non_financial_app_data(dir.path()).unwrap();
        assert!(dir.path().join("credentials.enc").exists() && !dir.path().join("config.json").exists()); ProcessJobObject::new_kill_on_close().unwrap().terminate_all(); }
    #[cfg(target_os = "linux")]
    #[test]
    fn linux_process_job_object_kills_child_process_group_on_drop() { let mut cmd = Command::new("sleep"); cmd.arg("60"); configure_child_death_signal(&mut cmd);
        let mut child = cmd.spawn().expect("spawn sleep"); { let job = ProcessJobObject::attach_pid(child.id()).expect("attach pid");
            assert!(job.assign_pid(0).is_err() && job.assign_pid(1).is_err()); } assert!(!child.wait().expect("reap killed child").success()); }
    #[cfg(target_os = "linux")]
    #[test]
    fn linux_child_death_signal_enforces_no_new_privs() { let mut cmd = Command::new("/bin/sh"); cmd.args(["-c", "grep '^NoNewPrivs:' /proc/self/status"]);
        configure_child_death_signal(&mut cmd); let out = cmd.output().expect("run child to inspect NoNewPrivs");
        assert!(out.status.success() && String::from_utf8_lossy(&out.stdout).contains("NoNewPrivs:\t1")); }
    #[cfg(not(windows))]
    #[test]
    fn plaintext_keyfile_fallback_fails_closed_without_explicit_opt_in() {
        assert!(!SecretStore::plaintext_keyfile_fallback_gate(false, None));
        assert!(!SecretStore::plaintext_keyfile_fallback_gate(false, Some("0")));
        assert!(!SecretStore::plaintext_keyfile_fallback_gate(false, Some("true")));
        assert!(SecretStore::plaintext_keyfile_fallback_gate(false, Some("1")));
        assert!(SecretStore::plaintext_keyfile_fallback_gate(true, None));
    }
    #[test]
    fn linux_secret_service_decoder_accepts_canonical_hex_and_legacy_raw_32_bytes() {
        let key = [0xABu8; 32];
        let hex_bytes = format!("{}\n", hex::encode(key)).into_bytes();
        assert_eq!(decode_secret_service_master_key(&hex_bytes), Some(key));
        assert_eq!(decode_secret_service_master_key(&key), Some(key));
        assert_eq!(decode_secret_service_master_key(b"too-short"), None);
        assert_eq!(decode_secret_service_master_key(&[b'z'; 64]), None);
    }
    #[test]
    fn storage_error_crypto_and_secret_tool_classifiers_preserve_fail_closed_diagnostics() {
        let msg = StorageError::Crypto("Linux Secret Service keyring is locked".into()).to_string();
        assert!(msg.contains("Linux Secret Service keyring is locked"), "unexpected display: {msg}");
        assert_eq!(parse_gdbus_locked_property("(<false>,)\n"), Some(false));
        assert_eq!(parse_gdbus_locked_property("(<true>,)\n"), Some(true));
        assert_eq!(parse_gdbus_locked_property("unexpected"), None);
        let key = [0xCDu8; 32];
        let hex_out = format!("{}\n", hex::encode(key)).into_bytes();
        assert_eq!(classify_secret_tool_lookup(Some(0), &hex_out, "").unwrap(), Some(key));
        assert_eq!(classify_secret_tool_lookup(Some(1), b"", "").unwrap(), None);
        assert!(classify_secret_tool_lookup(Some(1), b"", "Prompt dismissed or collection locked").is_err());
        assert!(classify_secret_tool_lookup(Some(0), b"not-a-valid-key", "").is_err());
        assert!(ensure_secret_service_unlocked_for_create(parse_gdbus_locked_property("(<false>,)\n")).is_ok());
        assert!(ensure_secret_service_unlocked_for_create(parse_gdbus_locked_property("(<true>,)\n")).is_err());
        assert!(ensure_secret_service_unlocked_for_create(parse_gdbus_locked_property("unexpected")).is_err());
    }
    #[cfg(target_os = "macos")]
    #[test]
    fn macos_keychain_migrates_legacy_plaintext_key_and_deletes_file() {
        let dir = tempfile::tempdir().unwrap();
        let kc_path = dir.path().join("test-migration.keychain-db");
        let created = Command::new("/usr/bin/security")
            .args(["create-keychain", "-p", "test-kc-pass"])
            .arg(&kc_path)
            .status()
            .unwrap();
        assert!(created.success());
        let unlocked = Command::new("/usr/bin/security")
            .args(["unlock-keychain", "-p", "test-kc-pass"])
            .arg(&kc_path)
            .status()
            .unwrap();
        assert!(unlocked.success());

        // Seed legacy plaintext key file.
        let legacy_key = [0x42u8; 32];
        let legacy_path = dir.path().join(".cloak-secret-key");
        write_owner_only_atomically(&legacy_path, &legacy_key).unwrap();
        assert!(legacy_path.is_file());

        // Migrate into macOS Keychain -> returns identical key and removes plaintext file!
        let migrated = macos_keychain_impl::load_master_key_in(dir.path(), true, Some(&kc_path)).unwrap();
        assert_eq!(migrated, legacy_key);
        assert!(!legacy_path.exists(), "legacy plaintext .cloak-secret-key must be deleted after Keychain migration");

        // Subsequent reads succeed from Keychain without any file on disk.
        let loaded = macos_keychain_impl::load_master_key_in(dir.path(), false, Some(&kc_path)).unwrap();
        assert_eq!(loaded, legacy_key);

        let _ = Command::new("/usr/bin/security").arg("delete-keychain").arg(&kc_path).status();
    }
    #[cfg(windows)]
    #[test]
    fn windows_process_job_object_enforces_kill_on_close_and_ui_isolation() { let job = ProcessJobObject::new_kill_on_close().expect("create hardened job object");
        let (limits, ui) = windows_impl::query_job_restrictions(&job.inner).expect("query job restrictions");
        assert_eq!(limits & windows_impl::WORKER_JOB_LIMIT_FLAGS, windows_impl::WORKER_JOB_LIMIT_FLAGS);
        assert_eq!(ui & windows_impl::WORKER_JOB_UI_RESTRICTIONS, windows_impl::WORKER_JOB_UI_RESTRICTIONS); } }
