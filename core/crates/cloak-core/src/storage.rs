use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

#[cfg(not(windows))]
use chacha20poly1305::aead::{Aead, KeyInit, OsRng, Payload};
#[cfg(not(windows))]
use chacha20poly1305::{ChaCha20Poly1305, Nonce};
#[cfg(not(windows))]
use rand::RngCore;
use thiserror::Error;
use uuid::Uuid;
#[cfg(not(windows))]
use zeroize::Zeroize;

#[derive(Debug, Error)]
pub enum StorageError {
    #[error("Cloak couldn't read or save a file. Check free space, then try again.")]
    Io(#[from] io::Error),
    #[error("Cloak couldn't lock or unlock a saved secret. Try again.")]
    Crypto(String),
    #[error("Cloak couldn't keep a file private to your account. Try again.")]
    Permissions(String),
}

/// Returns the user's home directory across Windows, macOS, and Linux.
pub fn user_home_dir() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        if let Ok(profile) = std::env::var("USERPROFILE")
            && !profile.trim().is_empty()
        {
            return Some(PathBuf::from(profile));
        }
        if let (Ok(drive), Ok(path)) = (std::env::var("HOMEDRIVE"), std::env::var("HOMEPATH")) {
            let combined = format!("{drive}{path}");
            if !combined.trim().is_empty() {
                return Some(PathBuf::from(combined));
            }
        }
        None
    }
    #[cfg(not(windows))]
    {
        std::env::var_os("HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    }
}

/// Default owner-only application support directory for Cloak state, audit logs, and ledgers.
pub fn default_data_dir() -> PathBuf {
    #[cfg(windows)]
    {
        if let Ok(local_app_data) = std::env::var("LOCALAPPDATA")
            && !local_app_data.trim().is_empty()
        {
            return PathBuf::from(local_app_data).join("Regents").join("Cloak");
        }
        user_home_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join(".cloak")
    }
    #[cfg(target_os = "macos")]
    {
        user_home_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join("Library")
            .join("Application Support")
            .join("Regents Cloak")
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        if let Ok(xdg) = std::env::var("XDG_DATA_HOME")
            && !xdg.trim().is_empty()
        {
            return PathBuf::from(xdg).join("regents-cloak");
        }
        user_home_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join(".local")
            .join("share")
            .join("regents-cloak")
    }
}

/// Creates `dir` (and parents) and applies owner-only permissions:
/// - Unix: `0o700`
/// - Windows: protected owner-only DACL via `SetNamedSecurityInfoW` granting `GENERIC_ALL`
///   exclusively to the current user SID (with inheritance stripped).
pub fn make_owner_only_dir(dir: &Path) -> io::Result<()> {
    fs::create_dir_all(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
    }
    #[cfg(windows)]
    {
        windows_impl::set_owner_only_dacl(dir, true)?;
    }
    Ok(())
}

/// The per-boot directory is private to the owner and readable by the Windows
/// Host Compute Service. Both entries inherit onto the two staged boot files.
#[cfg(windows)]
pub(crate) fn set_hyperv_boot_directory_permissions(dir: &Path) -> io::Result<()> {
    windows_impl::set_private_dacl(dir, true, true)
}

/// Applies owner-only permissions to an existing file (`0o600` on Unix, protected owner-only
/// DACL on Windows).
pub fn set_owner_only_file_permissions(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
    }
    #[cfg(windows)]
    {
        windows_impl::set_owner_only_dacl(path, false)?;
    }
    Ok(())
}

/// Atomically writes `data` to `path` with owner-only permissions (`0o600` on Unix,
/// owner-only DACL on Windows) using a same-directory temp file + `sync_all()` + atomic replace.
pub fn write_owner_only_atomically(path: &Path, data: &[u8]) -> io::Result<()> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    make_owner_only_dir(parent)?;

    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("cloak-data");
    let tmp_path = parent.join(format!(".{file_name}.{}.tmp", Uuid::new_v4()));

    let write_result = (|| -> io::Result<()> {
        let mut opts = OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut file = opts.open(&tmp_path)?;
        file.write_all(data)?;
        file.sync_all()?;
        drop(file);
        set_owner_only_file_permissions(&tmp_path)?;
        atomic_replace(&tmp_path, path)?;
        // Re-assert owner-only ACL on destination (defense-in-depth on Windows NTFS).
        #[cfg(windows)]
        {
            let _ = set_owner_only_file_permissions(path);
        }
        Ok(())
    })();

    if write_result.is_err() {
        let _ = fs::remove_file(&tmp_path);
    }
    write_result
}

/// Appends a single UTF-8/binary line plus trailing `\n` to an owner-only file.
pub fn append_owner_only_line(path: &Path, line: &[u8]) -> io::Result<()> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    make_owner_only_dir(parent)?;

    let existed = path.exists();
    let mut opts = OpenOptions::new();
    opts.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut file = opts.open(path)?;
    file.write_all(line)?;
    if !line.ends_with(b"\n") {
        file.write_all(b"\n")?;
    }
    file.flush()?;
    drop(file);
    if !existed {
        set_owner_only_file_permissions(path)?;
    }
    Ok(())
}

fn atomic_replace(src: &Path, dst: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        fs::rename(src, dst)
    }
    #[cfg(windows)]
    {
        windows_impl::move_file_replace(src, dst)
    }
}

/// Cross-platform OS-bound secret encryption for sensitive material at rest.
///
/// - On **Windows**: uses native DPAPI (`CryptProtectData` / `CryptUnprotectData`,
///   current-user scope, `CRYPTPROTECT_UI_FORBIDDEN`) bound to the current Windows user account.
/// - On **Unix**: uses a local owner-only (`0o600`) master key wrapped with `ChaCha20-Poly1305`
///   and the provided `entropy` as Additional Authenticated Data (AAD), storing the master key
///   in `key_dir/.cloak-secret-key` (or explicit key path).
pub struct SecretStore {
    #[cfg_attr(windows, allow(dead_code))]
    key_dir: PathBuf,
}

impl SecretStore {
    pub fn new(key_dir: impl Into<PathBuf>) -> Self {
        Self {
            key_dir: key_dir.into(),
        }
    }

    pub fn default_store() -> Self {
        Self::new(default_data_dir())
    }

    pub fn protect(&self, plaintext: &[u8], entropy: &[u8]) -> Result<Vec<u8>, StorageError> {
        #[cfg(windows)]
        {
            windows_impl::dpapi_protect(plaintext, entropy)
        }
        #[cfg(not(windows))]
        {
            self.unix_protect(plaintext, entropy)
        }
    }

    pub fn unprotect(&self, ciphertext: &[u8], entropy: &[u8]) -> Result<Vec<u8>, StorageError> {
        #[cfg(windows)]
        {
            windows_impl::dpapi_unprotect(ciphertext, entropy)
        }
        #[cfg(not(windows))]
        {
            self.unix_unprotect(ciphertext, entropy)
        }
    }

    #[cfg(not(windows))]
    const UNIX_MAGIC: &'static [u8; 8] = b"CLKSEC01";

    #[cfg(not(windows))]
    fn unix_key_path(&self) -> PathBuf {
        self.key_dir.join(".cloak-secret-key")
    }

    #[cfg(not(windows))]
    fn load_or_create_unix_key(&self) -> Result<[u8; 32], StorageError> {
        let path = self.unix_key_path();
        if path.exists() {
            let bytes = fs::read(&path)?;
            if bytes.len() != 32 {
                return Err(StorageError::Crypto(
                    "local secret master key has invalid length".to_string(),
                ));
            }
            let mut key = [0u8; 32];
            key.copy_from_slice(&bytes);
            return Ok(key);
        }
        let mut key = [0u8; 32];
        OsRng.fill_bytes(&mut key);
        write_owner_only_atomically(&path, &key)?;
        Ok(key)
    }

    #[cfg(not(windows))]
    fn unix_protect(&self, plaintext: &[u8], entropy: &[u8]) -> Result<Vec<u8>, StorageError> {
        let mut key = self.load_or_create_unix_key()?;
        let cipher = ChaCha20Poly1305::new_from_slice(&key)
            .map_err(|e| StorageError::Crypto(e.to_string()))?;
        key.zeroize();

        let mut nonce_bytes = [0u8; 12];
        OsRng.fill_bytes(&mut nonce_bytes);
        let nonce = Nonce::from_slice(&nonce_bytes);

        let sealed = cipher
            .encrypt(
                nonce,
                Payload {
                    msg: plaintext,
                    aad: entropy,
                },
            )
            .map_err(|_| StorageError::Crypto("encryption failed".to_string()))?;

        let mut out = Vec::with_capacity(Self::UNIX_MAGIC.len() + 12 + sealed.len());
        out.extend_from_slice(Self::UNIX_MAGIC);
        out.extend_from_slice(&nonce_bytes);
        out.extend_from_slice(&sealed);
        Ok(out)
    }

    #[cfg(not(windows))]
    fn unix_unprotect(&self, ciphertext: &[u8], entropy: &[u8]) -> Result<Vec<u8>, StorageError> {
        let header_len = Self::UNIX_MAGIC.len() + 12;
        if ciphertext.len() < header_len + 16 || &ciphertext[..Self::UNIX_MAGIC.len()] != Self::UNIX_MAGIC
        {
            return Err(StorageError::Crypto(
                "invalid secret envelope header".to_string(),
            ));
        }
        let mut key = self.load_or_create_unix_key()?;
        let cipher = ChaCha20Poly1305::new_from_slice(&key)
            .map_err(|e| StorageError::Crypto(e.to_string()))?;
        key.zeroize();

        let nonce = Nonce::from_slice(&ciphertext[Self::UNIX_MAGIC.len()..header_len]);
        let body = &ciphertext[header_len..];
        cipher
            .decrypt(
                nonce,
                Payload {
                    msg: body,
                    aad: entropy,
                },
            )
            .map_err(|_| StorageError::Crypto("authentication failed".to_string()))
    }
}

#[cfg(windows)]
pub(crate) use windows_impl::{current_user_sid_string, runs_as_this_account};

#[cfg(windows)]
mod windows_impl {
    use std::ffi::OsStr;
    use std::io;
    use std::os::windows::ffi::OsStrExt;
    use std::path::Path;
    use std::ptr;

    use windows_sys::Win32::Foundation::{
        CloseHandle, ERROR_SUCCESS, GENERIC_ALL, HANDLE, LocalFree,
    };
    use windows_sys::Win32::Security::Authorization::{
        ConvertSidToStringSidA, EXPLICIT_ACCESS_W, NO_MULTIPLE_TRUSTEE, SE_FILE_OBJECT, SET_ACCESS,
        SetEntriesInAclW, SetNamedSecurityInfoW, TRUSTEE_IS_SID, TRUSTEE_IS_USER, TRUSTEE_W,
    };
    use windows_sys::Win32::Security::Cryptography::{
        CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
    };
    use windows_sys::Win32::Security::{
        ACL, CONTAINER_INHERIT_ACE, CreateWellKnownSid, DACL_SECURITY_INFORMATION, EqualSid, GetTokenInformation,
        NO_INHERITANCE, OBJECT_INHERIT_ACE, PROTECTED_DACL_SECURITY_INFORMATION, TOKEN_QUERY,
        SECURITY_MAX_SID_SIZE, TOKEN_USER, TokenUser, WinLocalSystemSid,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_GENERIC_EXECUTE, FILE_GENERIC_READ, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH,
        MoveFileExW,
    };
    use windows_sys::Win32::System::Threading::{
        GetCurrentProcess, OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    use zeroize::Zeroize;

    use super::StorageError;

    fn to_wide_null(s: &OsStr) -> Vec<u16> {
        s.encode_wide().chain(std::iter::once(0)).collect()
    }

    pub fn move_file_replace(src: &Path, dst: &Path) -> io::Result<()> {
        let src_w = to_wide_null(src.as_os_str());
        let dst_w = to_wide_null(dst.as_os_str());
        let ok = unsafe {
            MoveFileExW(
                src_w.as_ptr(),
                dst_w.as_ptr(),
                MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
            )
        };
        if ok == 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(())
        }
    }

    pub fn set_owner_only_dacl(path: &Path, is_dir: bool) -> io::Result<()> {
        set_private_dacl(path, is_dir, false)
    }

    // TokenUser returns a pointer into its caller-owned, pointer-aligned buffer.
    struct ProcessUser(Vec<usize>);

    impl ProcessUser {
        fn sid(&self) -> windows_sys::Win32::Security::PSID {
            unsafe { (*self.0.as_ptr().cast::<TOKEN_USER>()).User.Sid }
        }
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

    /// The account `process` runs as.
    fn process_user(process: HANDLE) -> io::Result<ProcessUser> {
        unsafe {
            let mut token: HANDLE = ptr::null_mut();
            if OpenProcessToken(process, TOKEN_QUERY, &mut token) == 0 {
                return Err(io::Error::last_os_error());
            }
            let _guard = HandleGuard(token);

            let mut needed: u32 = 0;
            GetTokenInformation(token, TokenUser, ptr::null_mut(), 0, &mut needed);
            if needed == 0 {
                return Err(io::Error::last_os_error());
            }
            let mut buf = vec![0usize; (needed as usize).div_ceil(size_of::<usize>())];
            if GetTokenInformation(
                token,
                TokenUser,
                buf.as_mut_ptr().cast(),
                needed,
                &mut needed,
            ) == 0
            {
                return Err(io::Error::last_os_error());
            }
            Ok(ProcessUser(buf))
        }
    }

    /// Whether the process `pid` runs as the same account as this one.
    pub(crate) fn runs_as_this_account(pid: u32) -> io::Result<bool> {
        let this = process_user(unsafe { GetCurrentProcess() })?;
        let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        if process.is_null() {
            return Err(io::Error::last_os_error());
        }
        let _guard = HandleGuard(process);
        let that = process_user(process)?;
        Ok(unsafe { EqualSid(this.sid(), that.sid()) } != 0)
    }

    pub(crate) fn current_user_sid_string() -> io::Result<String> {
        let user = process_user(unsafe { GetCurrentProcess() })?;
        unsafe {
            let mut text = ptr::null_mut();
            if ConvertSidToStringSidA(user.sid(), &mut text) == 0 {
                return Err(io::Error::last_os_error());
            }
            // Windows returns an allocated, NUL-terminated ASCII SID.
            let sid = std::ffi::CStr::from_ptr(text.cast())
                .to_string_lossy()
                .into_owned();
            LocalFree(text.cast());
            Ok(sid)
        }
    }

    pub(super) fn set_private_dacl(path: &Path, is_dir: bool, hyperv_boot: bool) -> io::Result<()> {
        let user = process_user(unsafe { GetCurrentProcess() })?;
        let user_sid = user.sid();
        unsafe {
            let ea = EXPLICIT_ACCESS_W {
                grfAccessPermissions: GENERIC_ALL,
                grfAccessMode: SET_ACCESS,
                grfInheritance: if is_dir {
                    OBJECT_INHERIT_ACE | CONTAINER_INHERIT_ACE
                } else {
                    NO_INHERITANCE
                },
                Trustee: TRUSTEE_W {
                    pMultipleTrustee: ptr::null_mut(),
                    MultipleTrusteeOperation: NO_MULTIPLE_TRUSTEE,
                    TrusteeForm: TRUSTEE_IS_SID,
                    TrusteeType: TRUSTEE_IS_USER,
                    ptstrName: user_sid.cast(),
                },
            };

            let mut entries = [ea; 2];
            let mut entry_count = 1;
            let mut system_sid = [0u32; SECURITY_MAX_SID_SIZE as usize / size_of::<u32>()];
            if hyperv_boot {
                let mut size = SECURITY_MAX_SID_SIZE;
                let sid = system_sid.as_mut_ptr().cast();
                if CreateWellKnownSid(WinLocalSystemSid, ptr::null_mut(), sid, &mut size) == 0 {
                    return Err(io::Error::last_os_error());
                }
                if EqualSid(user_sid, sid) == 0 {
                    entries[1] = EXPLICIT_ACCESS_W {
                        grfAccessPermissions: FILE_GENERIC_READ | FILE_GENERIC_EXECUTE,
                        Trustee: TRUSTEE_W {
                            ptstrName: sid.cast(),
                            ..ea.Trustee
                        },
                        ..ea
                    };
                    entry_count = 2;
                }
            }
            let mut dacl: *mut ACL = ptr::null_mut();
            let acl_status = SetEntriesInAclW(entry_count, entries.as_ptr(), ptr::null(), &mut dacl);
            if acl_status != ERROR_SUCCESS {
                return Err(io::Error::from_raw_os_error(acl_status as i32));
            }
            struct LocalFreeGuard(*mut ACL);
            impl Drop for LocalFreeGuard {
                fn drop(&mut self) {
                    if !self.0.is_null() {
                        unsafe {
                            LocalFree(self.0.cast());
                        }
                    }
                }
            }
            let _acl_guard = LocalFreeGuard(dacl);

            let wide_path = to_wide_null(path.as_os_str());
            let sec_status = SetNamedSecurityInfoW(
                wide_path.as_ptr(),
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
                ptr::null_mut(),
                ptr::null_mut(),
                dacl,
                ptr::null_mut(),
            );
            if sec_status != ERROR_SUCCESS {
                return Err(io::Error::from_raw_os_error(sec_status as i32));
            }
            Ok(())
        }
    }

    pub fn dpapi_protect(plaintext: &[u8], entropy: &[u8]) -> Result<Vec<u8>, StorageError> {
        let len_u32 = u32::try_from(plaintext.len())
            .map_err(|_| StorageError::Crypto("plaintext exceeds DPAPI limit".to_string()))?;
        let ent_len_u32 = u32::try_from(entropy.len())
            .map_err(|_| StorageError::Crypto("entropy exceeds DPAPI limit".to_string()))?;

        let mut in_copy = plaintext.to_vec();
        let mut ent_copy = entropy.to_vec();
        let data_in = CRYPT_INTEGER_BLOB {
            cbData: len_u32,
            pbData: if in_copy.is_empty() {
                ptr::null_mut()
            } else {
                in_copy.as_mut_ptr()
            },
        };
        let entropy_blob = CRYPT_INTEGER_BLOB {
            cbData: ent_len_u32,
            pbData: if ent_copy.is_empty() {
                ptr::null_mut()
            } else {
                ent_copy.as_mut_ptr()
            },
        };
        let entropy_ptr = if ent_copy.is_empty() {
            ptr::null()
        } else {
            &entropy_blob as *const _
        };
        let mut data_out = CRYPT_INTEGER_BLOB {
            cbData: 0,
            pbData: ptr::null_mut(),
        };

        let ok = unsafe {
            CryptProtectData(
                &data_in,
                ptr::null(),
                entropy_ptr,
                ptr::null(),
                ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut data_out,
            )
        };
        in_copy.zeroize();
        ent_copy.zeroize();

        if ok == 0 {
            return Err(StorageError::Crypto(format!(
                "DPAPI CryptProtectData failed: {}",
                io::Error::last_os_error()
            )));
        }

        let out = unsafe {
            let slice = std::slice::from_raw_parts(data_out.pbData, data_out.cbData as usize);
            let vec = slice.to_vec();
            LocalFree(data_out.pbData.cast());
            vec
        };
        Ok(out)
    }

    pub fn dpapi_unprotect(ciphertext: &[u8], entropy: &[u8]) -> Result<Vec<u8>, StorageError> {
        let len_u32 = u32::try_from(ciphertext.len())
            .map_err(|_| StorageError::Crypto("ciphertext exceeds DPAPI limit".to_string()))?;
        let ent_len_u32 = u32::try_from(entropy.len())
            .map_err(|_| StorageError::Crypto("entropy exceeds DPAPI limit".to_string()))?;

        let mut in_copy = ciphertext.to_vec();
        let mut ent_copy = entropy.to_vec();
        let data_in = CRYPT_INTEGER_BLOB {
            cbData: len_u32,
            pbData: if in_copy.is_empty() {
                ptr::null_mut()
            } else {
                in_copy.as_mut_ptr()
            },
        };
        let entropy_blob = CRYPT_INTEGER_BLOB {
            cbData: ent_len_u32,
            pbData: if ent_copy.is_empty() {
                ptr::null_mut()
            } else {
                ent_copy.as_mut_ptr()
            },
        };
        let entropy_ptr = if ent_copy.is_empty() {
            ptr::null()
        } else {
            &entropy_blob as *const _
        };
        let mut data_out = CRYPT_INTEGER_BLOB {
            cbData: 0,
            pbData: ptr::null_mut(),
        };

        let ok = unsafe {
            CryptUnprotectData(
                &data_in,
                ptr::null_mut(),
                entropy_ptr,
                ptr::null(),
                ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut data_out,
            )
        };
        ent_copy.zeroize();

        if ok == 0 {
            return Err(StorageError::Crypto(format!(
                "DPAPI CryptUnprotectData failed: {}",
                io::Error::last_os_error()
            )));
        }

        let out = unsafe {
            let slice = std::slice::from_raw_parts_mut(data_out.pbData, data_out.cbData as usize);
            let vec = slice.to_vec();
            slice.zeroize();
            LocalFree(data_out.pbData.cast());
            vec
        };
        Ok(out)
    }

    pub struct WinJobHandle(pub HANDLE);

    // SAFETY: Windows Job Object kernel handles are kernel-synchronized and may be moved or
    // dropped on any thread; all operations are performed exclusively through Win32 syscalls.
    unsafe impl Send for WinJobHandle {}
    unsafe impl Sync for WinJobHandle {}

    impl Drop for WinJobHandle {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    CloseHandle(self.0);
                }
                self.0 = ptr::null_mut();
            }
        }
    }

    pub fn create_kill_on_close_job() -> io::Result<WinJobHandle> {
        use windows_sys::Win32::System::JobObjects::{
            CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
            JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
            SetInformationJobObject,
        };

        let job = unsafe { CreateJobObjectW(ptr::null(), ptr::null()) };
        if job.is_null() {
            return Err(io::Error::last_os_error());
        }
        let handle = WinJobHandle(job);

        let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        let ok = unsafe {
            SetInformationJobObject(
                handle.0,
                JobObjectExtendedLimitInformation,
                (&info as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
                std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(handle)
    }

    pub fn assign_pid_to_job(job: &WinJobHandle, pid: u32) -> io::Result<()> {
        use windows_sys::Win32::System::JobObjects::AssignProcessToJobObject;
        use windows_sys::Win32::System::Threading::{
            OpenProcess, PROCESS_SET_QUOTA, PROCESS_TERMINATE,
        };

        let proc_handle = unsafe { OpenProcess(PROCESS_SET_QUOTA | PROCESS_TERMINATE, 0, pid) };
        if proc_handle.is_null() {
            return Err(io::Error::last_os_error());
        }
        let ok = unsafe { AssignProcessToJobObject(job.0, proc_handle) };
        let err = io::Error::last_os_error();
        unsafe {
            CloseHandle(proc_handle);
        }
        if ok == 0 {
            return Err(err);
        }
        Ok(())
    }
}

/// A process's program and arguments, as `Command` holds them.
pub fn command_line(cmd: &std::process::Command) -> Vec<String> {
    std::iter::once(cmd.get_program())
        .chain(cmd.get_args())
        .map(|word| word.to_string_lossy().into_owned())
        .collect()
}

/// Cross-platform child-process lifetime guard.
///
/// On Windows, wraps a Win32 Job Object configured with `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`
/// so managed daemons (`tor.exe`, `llama-server.exe`, `cloak-sender.exe`) are guaranteed to
/// terminate immediately if the parent process exits or crashes. On Unix, acts as a zero-cost
/// marker while child lifecycles are bounded by explicit kill-on-drop and stdin/controller signals.
pub struct ProcessJobObject {
    #[cfg(windows)]
    inner: windows_impl::WinJobHandle,
}

impl std::fmt::Debug for ProcessJobObject {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProcessJobObject").finish()
    }
}

impl ProcessJobObject {
    /// Creates a new Job Object configured to kill assigned processes on close.
    pub fn new_kill_on_close() -> io::Result<Self> {
        #[cfg(windows)]
        {
            Ok(Self {
                inner: windows_impl::create_kill_on_close_job()?,
            })
        }
        #[cfg(not(windows))]
        {
            Ok(Self {})
        }
    }

    /// Assigns an existing child process ID to this Job Object.
    pub fn assign_pid(&self, pid: u32) -> io::Result<()> {
        #[cfg(windows)]
        {
            windows_impl::assign_pid_to_job(&self.inner, pid)
        }
        #[cfg(not(windows))]
        {
            let _ = pid;
            Ok(())
        }
    }

    /// Creates a Job Object and immediately assigns `pid` to it.
    pub fn attach_pid(pid: u32) -> io::Result<Self> {
        let job = Self::new_kill_on_close()?;
        job.assign_pid(pid)?;
        Ok(job)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn atomic_owner_only_write_and_permissions() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("nested").join("config.json");
        write_owner_only_atomically(&target, br#"{"ok":true}"#).unwrap();
        assert_eq!(fs::read(&target).unwrap(), br#"{"ok":true}"#);

        // Overwrite atomically.
        write_owner_only_atomically(&target, br#"{"ok":2}"#).unwrap();
        assert_eq!(fs::read(&target).unwrap(), br#"{"ok":2}"#);

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let dir_mode = fs::metadata(target.parent().unwrap())
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            let file_mode = fs::metadata(&target).unwrap().permissions().mode() & 0o777;
            assert_eq!(dir_mode, 0o700);
            assert_eq!(file_mode, 0o600);
        }
    }

    #[test]
    fn secret_store_roundtrip_and_entropy_binding() {
        let dir = tempfile::tempdir().unwrap();
        let store = SecretStore::new(dir.path());
        let secret = b"cloak-test-secret-material-1234";
        let entropy = b"regents-cloak-v1";

        let sealed = store.protect(secret, entropy).unwrap();
        assert_ne!(sealed, secret);
        assert_eq!(store.unprotect(&sealed, entropy).unwrap(), secret);
        assert!(store.unprotect(&sealed, b"wrong-entropy").is_err());
    }
}
