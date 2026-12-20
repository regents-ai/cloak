use std::ffi::{OsStr, c_void};
use std::fs::File;
use std::io;
use std::mem::{size_of, zeroed};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::FromRawHandle;
use std::path::{Path, PathBuf};
use std::ptr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use windows_sys::Win32::{
    Foundation::*,
    Security::{Authorization::*, Isolation::*, *},
    Storage::FileSystem::*,
    System::{JobObjects::*, Pipes::*, SystemServices::SE_GROUP_ENABLED, Threading::*, WindowsProgramming::*},
};

use crate::{
    AppContainerProbe, AppContainerProfileId, AppContainerSpawnSpec, ConfinedWinChild,
    NetworkCapabilityPolicy, SandboxError, StdioPolicy, build_unicode_env_block,
    build_windows_command_line, default_minimal_env, is_forbidden_broad_root,
    is_system_readonly_dir, strip_verbatim_and_reject_unc,
};

const HRESULT_ERROR_ALREADY_EXISTS: i32 = (0x8007_0000u32 | ERROR_ALREADY_EXISTS) as i32;
const RO_RIGHTS: u32 = FILE_GENERIC_READ | FILE_GENERIC_EXECUTE;
/// Modify-only rights: explicitly excludes `WRITE_DAC` and `WRITE_OWNER` (never `FILE_ALL_ACCESS`).
const RW_MODIFY_RIGHTS: u32 = FILE_GENERIC_READ | FILE_GENERIC_WRITE | FILE_GENERIC_EXECUTE | DELETE;
const _: () = assert!((RW_MODIFY_RIGHTS & (WRITE_DAC | WRITE_OWNER)) == 0);

// Windows SDK `winbase.h` 64-bit process creation mitigation policy bitmasks.
const MITIGATION_BASE: u64 = (1u64 << 32) | (1u64 << 52) | (1u64 << 56) | (1u64 << 60);
const MITIGATION_PROHIBIT_DYNAMIC_CODE: u64 = 1u64 << 36;
const JOB_BASE_LIMITS: u32 =
    JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION;
const JOB_UI_RESTRICTIONS: u32 = JOB_OBJECT_UILIMIT_DESKTOP | JOB_OBJECT_UILIMIT_DISPLAYSETTINGS
    | JOB_OBJECT_UILIMIT_EXITWINDOWS | JOB_OBJECT_UILIMIT_GLOBALATOMS | JOB_OBJECT_UILIMIT_HANDLES
    | JOB_OBJECT_UILIMIT_READCLIPBOARD | JOB_OBJECT_UILIMIT_SYSTEMPARAMETERS | JOB_OBJECT_UILIMIT_WRITECLIPBOARD;

fn wide_os(s: &OsStr) -> Vec<u16> { s.encode_wide().chain(std::iter::once(0)).collect() }
fn wide_str(s: &str) -> Vec<u16> { s.encode_utf16().chain(std::iter::once(0)).collect() }

fn os_err(step: &'static str) -> SandboxError {
    let e = io::Error::last_os_error();
    SandboxError::OsError { step, code: e.raw_os_error().unwrap_or(-1), detail: e.to_string() }
}
fn win_ok(ok: i32, step: &'static str) -> Result<(), SandboxError> {
    if ok == 0 { Err(os_err(step)) } else { Ok(()) }
}
fn win_rc(rc: u32, step: &'static str) -> Result<(), SandboxError> {
    if rc == ERROR_SUCCESS { Ok(()) } else { Err(SandboxError::OsError { step, code: rc as i32, detail: io::Error::from_raw_os_error(rc as i32).to_string() }) }
}

struct SendHandle(HANDLE);
unsafe impl Send for SendHandle {}
unsafe impl Sync for SendHandle {}
impl SendHandle {
    fn into_raw(mut self) -> HANDLE {
        let raw = self.0;
        self.0 = ptr::null_mut();
        raw
    }
}
impl Drop for SendHandle {
    fn drop(&mut self) {
        if !self.0.is_null() && self.0 != INVALID_HANDLE_VALUE {
            unsafe { CloseHandle(self.0) };
            self.0 = ptr::null_mut();
        }
    }
}

struct OwnedSid(PSID);
impl Drop for OwnedSid {
    fn drop(&mut self) { if !self.0.is_null() { unsafe { FreeSid(self.0) }; } }
}

struct LocalGuard(*mut c_void);
impl Drop for LocalGuard {
    fn drop(&mut self) { if !self.0.is_null() { unsafe { LocalFree(self.0) }; } }
}

struct AttrListGuard(Vec<u64>);
impl AttrListGuard {
    fn new(count: u32) -> Result<Self, SandboxError> {
        let mut bytes: usize = 0;
        unsafe { InitializeProcThreadAttributeList(ptr::null_mut(), count, 0, &raw mut bytes) };
        if bytes == 0 { return Err(os_err("InitializeProcThreadAttributeList(size)")); }
        let mut buf = vec![0u64; bytes.div_ceil(size_of::<u64>())];
        win_ok(unsafe { InitializeProcThreadAttributeList(buf.as_mut_ptr().cast(), count, 0, &raw mut bytes) }, "InitializeProcThreadAttributeList")?;
        Ok(Self(buf))
    }
    fn as_ptr(&mut self) -> LPPROC_THREAD_ATTRIBUTE_LIST { self.0.as_mut_ptr().cast() }
    unsafe fn update(&mut self, attr: u32, val: *const c_void, sz: usize, step: &'static str) -> Result<(), SandboxError> {
        win_ok(unsafe { UpdateProcThreadAttribute(self.as_ptr(), 0, attr as usize, val, sz, ptr::null_mut(), ptr::null()) }, step)
    }
}
impl Drop for AttrListGuard {
    fn drop(&mut self) { unsafe { DeleteProcThreadAttributeList(self.as_ptr()) }; }
}

static ACL_LOCK: Mutex<()> = Mutex::new(());

struct RwAclGuard { dirs: Vec<PathBuf>, sid: PSID, armed: bool }
impl RwAclGuard {
    fn disarm(mut self) -> Vec<PathBuf> {
        self.armed = false;
        std::mem::take(&mut self.dirs)
    }
}
impl Drop for RwAclGuard {
    fn drop(&mut self) { if self.armed { revoke_all_rw(&self.dirs, self.sid); } }
}

fn revoke_all_rw(dirs: &[PathBuf], sid: PSID) {
    for dir in dirs {
        let _ = update_tree_ace(dir, sid, 0, REVOKE_ACCESS);
    }
}

pub(crate) struct WinChildInner {
    process: SendHandle,
    job: SendHandle,
    profile: AppContainerProfileId,
    ephemeral_rw_dirs: Vec<PathBuf>,
    exited: Option<u32>,
}

impl WinChildInner {
    fn wait_ms(&mut self, ms: u32) -> Result<Option<u32>, SandboxError> {
        if let Some(code) = self.exited { return Ok(Some(code)); }
        match unsafe { WaitForSingleObject(self.process.0, ms) } {
            WAIT_OBJECT_0 => {
                let mut code: u32 = 0;
                win_ok(unsafe { GetExitCodeProcess(self.process.0, &raw mut code) }, "GetExitCodeProcess")?;
                if code == STILL_ACTIVE as u32 { return Ok(None); }
                self.exited = Some(code);
                Ok(Some(code))
            }
            WAIT_TIMEOUT => Ok(None),
            _ => Err(os_err("WaitForSingleObject")),
        }
    }

    pub(crate) fn wait_timeout(&mut self, timeout: Duration) -> Result<Option<u32>, SandboxError> {
        self.wait_ms(u32::try_from(timeout.as_millis()).unwrap_or(INFINITE - 1))
    }

    pub(crate) fn wait_infinite(&mut self) -> Result<u32, SandboxError> {
        self.wait_ms(INFINITE)?.ok_or_else(|| os_err("WaitForSingleObject(INFINITE)"))
    }

    pub(crate) fn kill(&mut self) -> Result<(), SandboxError> {
        if self.exited.is_some() { return Ok(()); }
        unsafe {
            let _ = TerminateJobObject(self.job.0, 1);
            let _ = TerminateProcess(self.process.0, 1);
        }
        if unsafe { WaitForSingleObject(self.process.0, 2000) } == WAIT_OBJECT_0 {
            let mut code: u32 = 1;
            let _ = unsafe { GetExitCodeProcess(self.process.0, &raw mut code) };
            self.exited = Some(code);
        }
        Ok(())
    }
}

impl Drop for WinChildInner {
    fn drop(&mut self) {
        let _ = self.kill();
        if !self.ephemeral_rw_dirs.is_empty()
            && let Ok(sid) = ensure_profile_sid(self.profile)
        {
            revoke_all_rw(&self.ephemeral_rw_dirs, sid.0);
        }
    }
}

fn ensure_profile_sid(profile: AppContainerProfileId) -> Result<OwnedSid, SandboxError> {
    let (name, display) = (wide_str(profile.name()), wide_str(profile.display_name()));
    let mut sid: PSID = ptr::null_mut();
    let mut hr = unsafe { CreateAppContainerProfile(name.as_ptr(), display.as_ptr(), display.as_ptr(), ptr::null(), 0, &raw mut sid) };
    if hr == HRESULT_ERROR_ALREADY_EXISTS {
        hr = unsafe { DeriveAppContainerSidFromAppContainerName(name.as_ptr(), &raw mut sid) };
    }
    if hr < 0 || sid.is_null() {
        return Err(SandboxError::OsError { step: "CreateAppContainerProfile", code: hr, detail: format!("HRESULT 0x{:08x}", hr as u32) });
    }
    Ok(OwnedSid(sid))
}

fn reject_reparse_point(path: &Path) -> Result<(), SandboxError> {
    let attrs = unsafe { GetFileAttributesW(wide_os(path.as_os_str()).as_ptr()) };
    if attrs == INVALID_FILE_ATTRIBUTES { return Err(os_err("GetFileAttributesW")); }
    if (attrs & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
        return Err(SandboxError::InvalidSpec(format!("refusing reparse point/symlink: {}", path.display())));
    }
    Ok(())
}

fn canonical_safe_path(path: &Path, must_be_dir: bool) -> Result<PathBuf, SandboxError> {
    reject_reparse_point(path)?;
    let canon = std::fs::canonicalize(path)
        .map_err(|e| SandboxError::InvalidSpec(format!("cannot canonicalize {}: {e}", path.display())))?;
    let clean = strip_verbatim_and_reject_unc(&canon)?;
    reject_reparse_point(&clean)?;
    if must_be_dir != clean.is_dir() && (must_be_dir || !clean.is_file()) {
        return Err(SandboxError::InvalidSpec(format!("unexpected path type: {}", clean.display())));
    }
    Ok(clean)
}

/// Applies a DACL change on a single handle opened with `FILE_FLAG_OPEN_REPARSE_POINT` (caller
/// must hold `ACL_LOCK`). Returns `Ok(true)` if the pinned handle is a non-reparse directory,
/// `Ok(false)` if it is a non-reparse file or a skipped descendant reparse point.
fn apply_ace_pinned(
    path: &Path,
    sid: PSID,
    rights: u32,
    mode: i32,
    must_be_dir: bool,
) -> Result<bool, SandboxError> {
    let wide = wide_os(path.as_os_str());
    let raw = unsafe {
        CreateFileW(
            wide.as_ptr(),
            READ_CONTROL | WRITE_DAC,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            ptr::null(),
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
            ptr::null_mut(),
        )
    };
    if raw == INVALID_HANDLE_VALUE || raw.is_null() {
        return Err(os_err("CreateFileW(acl)"));
    }
    let handle = SendHandle(raw);
    let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { zeroed() };
    win_ok(unsafe { GetFileInformationByHandle(handle.0, &raw mut info) }, "GetFileInformationByHandle")?;
    if (info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
        return if must_be_dir {
            Err(SandboxError::InvalidSpec(format!("refusing reparse point/symlink: {}", path.display())))
        } else {
            Ok(false)
        };
    }
    let is_dir = (info.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY) != 0;
    if must_be_dir && !is_dir {
        return Err(SandboxError::InvalidSpec(format!("not a directory: {}", path.display())));
    }
    let (mut existing, mut sd): (*mut ACL, PSECURITY_DESCRIPTOR) = (ptr::null_mut(), ptr::null_mut());
    win_rc(
        unsafe { GetSecurityInfo(handle.0, SE_FILE_OBJECT, DACL_SECURITY_INFORMATION, ptr::null_mut(), ptr::null_mut(), &raw mut existing, ptr::null_mut(), &raw mut sd) },
        "GetSecurityInfo",
    )?;
    let _sd = LocalGuard(sd);
    let ea = EXPLICIT_ACCESS_W {
        grfAccessPermissions: rights,
        grfAccessMode: mode,
        grfInheritance: if is_dir { OBJECT_INHERIT_ACE | CONTAINER_INHERIT_ACE } else { 0 },
        Trustee: TRUSTEE_W {
            pMultipleTrustee: ptr::null_mut(),
            MultipleTrusteeOperation: NO_MULTIPLE_TRUSTEE,
            TrusteeForm: TRUSTEE_IS_SID,
            TrusteeType: TRUSTEE_IS_UNKNOWN,
            ptstrName: sid.cast(),
        },
    };
    let mut new_dacl: *mut ACL = ptr::null_mut();
    win_rc(unsafe { SetEntriesInAclW(1, &raw const ea, existing, &raw mut new_dacl) }, "SetEntriesInAclW")?;
    let _dacl = LocalGuard(new_dacl.cast());
    win_rc(
        unsafe { SetSecurityInfo(handle.0, SE_FILE_OBJECT, DACL_SECURITY_INFORMATION, ptr::null_mut(), ptr::null_mut(), new_dacl, ptr::null()) },
        "SetSecurityInfo",
    )?;
    Ok(is_dir)
}

/// Applies a handle-pinned DACL update to `root` and all existing non-reparse descendants.
///
/// Handle-based `SetSecurityInfo` sets inheritable ACEs for future children but does NOT
/// auto-propagate them to already-existing files/subdirectories, so we walk non-reparse
/// children explicitly while opening every target with `FILE_FLAG_OPEN_REPARSE_POINT`.
fn update_tree_ace(root: &Path, sid: PSID, rights: u32, mode: i32) -> Result<(), SandboxError> {
    let _acl_guard = ACL_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    apply_ace_pinned(root, sid, rights, mode, true)?;
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let child = entry.path();
            match apply_ace_pinned(&child, sid, rights, mode, false) {
                Ok(true) => stack.push(child),
                Ok(false) => {}
                Err(_) if mode == REVOKE_ACCESS => {}
                Err(err) => return Err(err),
            }
        }
    }
    Ok(())
}

/// Grants non-reparse read+execute access to the worker binary itself and its immediate parent
/// directory (plus direct sibling `.dll` files) without recursing into sibling build trees.
fn grant_executable_ro(exe: &Path, sid: PSID) -> Result<(), SandboxError> {
    if is_system_readonly_dir(exe) {
        return Ok(());
    }
    let _acl_guard = ACL_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    apply_ace_pinned(exe, sid, RO_RIGHTS, GRANT_ACCESS, false)?;
    if let Some(exe_dir) = exe.parent() && !is_system_readonly_dir(exe_dir) {
        apply_ace_pinned(exe_dir, sid, RO_RIGHTS, GRANT_ACCESS, true)?;
        if let Ok(entries) = std::fs::read_dir(exe_dir) {
            for entry in entries.flatten() {
                let p = entry.path();
                if p.extension().is_some_and(|e| e.eq_ignore_ascii_case("dll")) {
                    let _ = apply_ace_pinned(&p, sid, RO_RIGHTS, GRANT_ACCESS, false);
                }
            }
        }
    }
    Ok(())
}

fn inherit_sa() -> SECURITY_ATTRIBUTES {
    SECURITY_ATTRIBUTES { nLength: size_of::<SECURITY_ATTRIBUTES>() as u32, lpSecurityDescriptor: ptr::null_mut(), bInheritHandle: 1 }
}

fn open_nul(access: u32) -> Result<SendHandle, SandboxError> {
    let sa = inherit_sa();
    let h = unsafe { CreateFileW(wide_str(r"\\.\NUL").as_ptr(), access, FILE_SHARE_READ | FILE_SHARE_WRITE, &raw const sa, OPEN_EXISTING, FILE_ATTRIBUTE_NORMAL, ptr::null_mut()) };
    if h == INVALID_HANDLE_VALUE || h.is_null() { Err(os_err("CreateFileW(NUL)")) } else { Ok(SendHandle(h)) }
}

fn create_pipe(parent_writes: bool) -> Result<(SendHandle, SendHandle), SandboxError> {
    let sa = inherit_sa();
    let (mut r, mut w): (HANDLE, HANDLE) = (ptr::null_mut(), ptr::null_mut());
    win_ok(unsafe { CreatePipe(&raw mut r, &raw mut w, &raw const sa, 0) }, "CreatePipe")?;
    let (parent, child) = if parent_writes { (SendHandle(w), SendHandle(r)) } else { (SendHandle(r), SendHandle(w)) };
    win_ok(unsafe { SetHandleInformation(parent.0, HANDLE_FLAG_INHERIT, 0) }, "SetHandleInformation")?;
    Ok((parent, child))
}

struct CapabilityBuf {
    sids: [[u32; SECURITY_MAX_SID_SIZE as usize / size_of::<u32>()]; 2],
    attrs: [SID_AND_ATTRIBUTES; 2],
    count: usize,
}

fn build_capability_sids(policy: NetworkCapabilityPolicy) -> Result<CapabilityBuf, SandboxError> {
    let kinds: &[i32] = match policy {
        NetworkCapabilityPolicy::ZeroNetwork => &[],
        NetworkCapabilityPolicy::P2pOutboundOnly => &[WinCapabilityInternetClientSid],
        NetworkCapabilityPolicy::P2pClientAndServer => &[WinCapabilityInternetClientSid, WinCapabilityInternetClientServerSid],
    };
    let mut out = CapabilityBuf {
        sids: [[0u32; SECURITY_MAX_SID_SIZE as usize / size_of::<u32>()]; 2],
        attrs: [SID_AND_ATTRIBUTES { Sid: ptr::null_mut(), Attributes: 0 }; 2],
        count: kinds.len(),
    };
    for (i, &kind) in kinds.iter().enumerate() {
        let mut sz = SECURITY_MAX_SID_SIZE;
        let p: PSID = out.sids[i].as_mut_ptr().cast();
        win_ok(unsafe { CreateWellKnownSid(kind, ptr::null_mut(), p, &raw mut sz) }, "CreateWellKnownSid")?;
        out.attrs[i] = SID_AND_ATTRIBUTES { Sid: p, Attributes: SE_GROUP_ENABLED as u32 };
    }
    Ok(out)
}

fn query_token_buf(token: HANDLE, class: i32) -> Result<(Vec<usize>, usize), SandboxError> {
    let mut needed: u32 = 0;
    unsafe { GetTokenInformation(token, class, ptr::null_mut(), 0, &raw mut needed) };
    if needed == 0 { return Err(os_err("GetTokenInformation(size)")); }
    let mut buf = vec![0usize; (needed as usize).div_ceil(size_of::<usize>())];
    win_ok(unsafe { GetTokenInformation(token, class, buf.as_mut_ptr().cast(), needed, &raw mut needed) }, "GetTokenInformation")?;
    Ok((buf, needed as usize))
}

fn verify_process_token(
    process: HANDLE,
    expected_profile_sid: Option<PSID>,
    expected_net: NetworkCapabilityPolicy,
) -> Result<(), SandboxError> {
    let mut token: HANDLE = ptr::null_mut();
    win_ok(unsafe { OpenProcessToken(process, TOKEN_QUERY, &raw mut token) }, "OpenProcessToken")?;
    let _token = SendHandle(token);

    let (is_ac_buf, is_ac_len) = query_token_buf(token, TokenIsAppContainer)?;
    if is_ac_len < size_of::<u32>() || unsafe { *is_ac_buf.as_ptr().cast::<u32>() } != 1 {
        return Err(SandboxError::VerificationFailed("process token is not an AppContainer".into()));
    }
    let (ac_buf, ac_len) = query_token_buf(token, TokenAppContainerSid)?;
    if ac_len < size_of::<TOKEN_APPCONTAINER_INFORMATION>() {
        return Err(SandboxError::VerificationFailed("truncated TokenAppContainerSid buffer".into()));
    }
    let ac_sid = unsafe { (*ac_buf.as_ptr().cast::<TOKEN_APPCONTAINER_INFORMATION>()).TokenAppContainer };
    if ac_sid.is_null() {
        return Err(SandboxError::VerificationFailed("TokenAppContainerSid is null".into()));
    }
    if let Some(exp) = expected_profile_sid && unsafe { EqualSid(ac_sid, exp) } == 0 {
        return Err(SandboxError::VerificationFailed("AppContainer SID mismatch".into()));
    }
    let expected_caps = build_capability_sids(expected_net)?;
    let (grp_buf, grp_len) = query_token_buf(token, TokenCapabilities)?;
    // When `GroupCount == 0` (`ZeroNetwork`), Windows returns only the `u32` header (4-8 bytes),
    // smaller than `size_of::<TOKEN_GROUPS>()` because `Groups` is an ANYSIZE_ARRAY[1] FAM.
    if grp_len < size_of::<u32>() {
        return Err(SandboxError::VerificationFailed("truncated TokenCapabilities buffer".into()));
    }
    let actual_count = unsafe { *grp_buf.as_ptr().cast::<u32>() } as usize;
    if actual_count != expected_caps.count {
        return Err(SandboxError::VerificationFailed(format!("expected {} capabilities, got {actual_count}", expected_caps.count)));
    }
    if actual_count > 0 {
        let groups_offset = std::mem::offset_of!(TOKEN_GROUPS, Groups);
        let min_bytes = groups_offset
            .saturating_add(actual_count.saturating_mul(size_of::<SID_AND_ATTRIBUTES>()));
        if grp_len < min_bytes || grp_buf.len().saturating_mul(size_of::<usize>()) < min_bytes {
            return Err(SandboxError::VerificationFailed("truncated TokenCapabilities entries".into()));
        }
        let groups_ptr = unsafe { grp_buf.as_ptr().cast::<u8>().add(groups_offset).cast::<SID_AND_ATTRIBUTES>() };
        let groups = unsafe { std::slice::from_raw_parts(groups_ptr, actual_count) };
        for sid_buf in expected_caps.sids.iter().take(expected_caps.count) {
            let exp_sid: PSID = sid_buf.as_ptr().cast_mut().cast();
            if !groups.iter().any(|g| (g.Attributes & (SE_GROUP_ENABLED as u32)) != 0 && unsafe { EqualSid(g.Sid, exp_sid) } != 0) {
                return Err(SandboxError::VerificationFailed("token capability SID mismatch".into()));
            }
        }
    }
    Ok(())
}

fn set_job_info<T>(job: HANDLE, class: i32, val: &T, step: &'static str) -> Result<(), SandboxError> {
    win_ok(unsafe { SetInformationJobObject(job, class, (val as *const T).cast(), size_of::<T>() as u32) }, step)
}

fn create_confined_job(spec: &AppContainerSpawnSpec) -> Result<SendHandle, SandboxError> {
    let job = unsafe { CreateJobObjectW(ptr::null(), ptr::null()) };
    if job.is_null() { return Err(os_err("CreateJobObjectW")); }
    let guard = SendHandle(job);
    let mut ext: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { zeroed() };
    ext.BasicLimitInformation.LimitFlags = JOB_BASE_LIMITS;
    if let Some(n) = spec.max_active_processes {
        ext.BasicLimitInformation.LimitFlags |= JOB_OBJECT_LIMIT_ACTIVE_PROCESS;
        ext.BasicLimitInformation.ActiveProcessLimit = n;
    }
    if let Some(mem) = spec.max_job_memory_bytes {
        ext.BasicLimitInformation.LimitFlags |= JOB_OBJECT_LIMIT_JOB_MEMORY;
        ext.JobMemoryLimit = mem;
    }
    set_job_info(guard.0, JobObjectExtendedLimitInformation, &ext, "SetInformationJobObject(ExtendedLimit)")?;
    set_job_info(guard.0, JobObjectBasicUIRestrictions, &JOBOBJECT_BASIC_UI_RESTRICTIONS { UIRestrictionsClass: JOB_UI_RESTRICTIONS }, "SetInformationJobObject(BasicUI)")?;
    Ok(guard)
}

fn prepare_acl_dirs(spec: &AppContainerSpawnSpec, exe: &Path, sid: PSID) -> Result<RwAclGuard, SandboxError> {
    // Validate ALL readonly, readwrite, and executable parent paths BEFORE mutating any NTFS ACL.
    let ro_dirs: Vec<PathBuf> = spec.readonly_dirs.iter().map(|d| canonical_safe_path(d, true)).collect::<Result<_, _>>()?;
    if let Some(exe_dir) = exe.parent() && !is_system_readonly_dir(exe_dir) && is_forbidden_broad_root(exe_dir) {
        return Err(SandboxError::InvalidSpec(format!("refusing executable read-only grant on {}", exe_dir.display())));
    }
    for dir in &ro_dirs {
        if !is_system_readonly_dir(dir) && is_forbidden_broad_root(dir) {
            return Err(SandboxError::InvalidSpec(format!("refusing read-only grant on {}", dir.display())));
        }
    }
    let mut rw_dirs = Vec::with_capacity(spec.readwrite_dirs.len());
    for d in &spec.readwrite_dirs {
        let clean = canonical_safe_path(d, true)?;
        if is_forbidden_broad_root(&clean) || is_system_readonly_dir(&clean) {
            return Err(SandboxError::InvalidSpec(format!("refusing read-write grant on {}", clean.display())));
        }
        rw_dirs.push(clean);
    }
    for dir in &ro_dirs {
        if !is_system_readonly_dir(dir) {
            update_tree_ace(dir, sid, RO_RIGHTS, GRANT_ACCESS)?;
        }
    }
    if !ro_dirs.iter().any(|d| exe.starts_with(d)) {
        grant_executable_ro(exe, sid)?;
    }
    let mut rw_guard = RwAclGuard { dirs: Vec::with_capacity(rw_dirs.len()), sid, armed: true };
    for dir in rw_dirs {
        update_tree_ace(&dir, sid, RW_MODIFY_RIGHTS, GRANT_ACCESS)?;
        rw_guard.dirs.push(dir);
    }
    Ok(rw_guard)
}

pub(crate) fn spawn(spec: &AppContainerSpawnSpec) -> Result<ConfinedWinChild, SandboxError> {
    let (exe, cwd) = (canonical_safe_path(&spec.executable, false)?, canonical_safe_path(&spec.working_dir, true)?);
    let profile_sid = ensure_profile_sid(spec.profile)?;
    let rw_guard = prepare_acl_dirs(spec, &exe, profile_sid.0)?;

    let mut cmdline = build_windows_command_line(&exe, &spec.args)?;
    let env_block = build_unicode_env_block(&default_minimal_env(&rw_guard.dirs), &spec.env)?;
    let (exe_w, cwd_w) = (wide_os(exe.as_os_str()), wide_os(cwd.as_os_str()));

    let (parent_in, parent_out, parent_err, child_handles, h_in, h_out, h_err) = match spec.stdio {
        StdioPolicy::PipedStdioNullStderr => {
            let ((pi, ci), (po, co), ce) = (create_pipe(true)?, create_pipe(false)?, open_nul(GENERIC_WRITE)?);
            let (hi, ho, he) = (ci.0, co.0, ce.0);
            (Some(pi), Some(po), None, vec![ci, co, ce], hi, ho, he)
        }
        StdioPolicy::PipedAll => {
            let ((pi, ci), (po, co), (pe, ce)) = (create_pipe(true)?, create_pipe(false)?, create_pipe(false)?);
            let (hi, ho, he) = (ci.0, co.0, ce.0);
            (Some(pi), Some(po), Some(pe), vec![ci, co, ce], hi, ho, he)
        }
        StdioPolicy::AllNull => {
            let (ci, co) = (open_nul(GENERIC_READ)?, open_nul(GENERIC_WRITE)?);
            let (hi, ho) = (ci.0, co.0);
            (None, None, None, vec![ci, co], hi, ho, ho)
        }
    };
    let handle_list: Vec<HANDLE> = child_handles.iter().map(|h| h.0).collect();

    let mut cap_buf = build_capability_sids(spec.network)?;
    for i in 0..cap_buf.count {
        cap_buf.attrs[i].Sid = cap_buf.sids[i].as_mut_ptr().cast();
    }
    let sec_caps = SECURITY_CAPABILITIES {
        AppContainerSid: profile_sid.0,
        Capabilities: if cap_buf.count == 0 { ptr::null_mut() } else { cap_buf.attrs.as_mut_ptr() },
        CapabilityCount: cap_buf.count as u32,
        Reserved: 0,
    };
    let mitigation = MITIGATION_BASE | if spec.allow_dynamic_code { 0 } else { MITIGATION_PROHIBIT_DYNAMIC_CODE };
    let restrict_child = spec.max_active_processes == Some(1);
    let child_policy: u32 = PROCESS_CREATION_CHILD_PROCESS_RESTRICTED;
    let mut attr_list = AttrListGuard::new(if restrict_child { 4 } else { 3 })?;
    unsafe {
        attr_list.update(PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES, (&raw const sec_caps).cast(), size_of::<SECURITY_CAPABILITIES>(), "attr(SECURITY_CAPABILITIES)")?;
        attr_list.update(PROC_THREAD_ATTRIBUTE_HANDLE_LIST, handle_list.as_ptr().cast(), handle_list.len() * size_of::<HANDLE>(), "attr(HANDLE_LIST)")?;
        attr_list.update(PROC_THREAD_ATTRIBUTE_MITIGATION_POLICY, (&raw const mitigation).cast(), size_of::<u64>(), "attr(MITIGATION_POLICY)")?;
        if restrict_child {
            attr_list.update(PROC_THREAD_ATTRIBUTE_CHILD_PROCESS_POLICY, (&raw const child_policy).cast(), size_of::<u32>(), "attr(CHILD_PROCESS_POLICY)")?;
        }
    }

    let mut si_ex: STARTUPINFOEXW = unsafe { zeroed() };
    si_ex.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
    si_ex.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
    (si_ex.StartupInfo.hStdInput, si_ex.StartupInfo.hStdOutput, si_ex.StartupInfo.hStdError) = (h_in, h_out, h_err);
    si_ex.lpAttributeList = attr_list.as_ptr();

    let mut pi: PROCESS_INFORMATION = unsafe { zeroed() };
    // Use `DETACHED_PROCESS` (not `CREATE_NO_WINDOW`) so console workers (`node.exe`, Rust helpers)
    // do not spawn `conhost.exe` during `kernelbase.dll` init, which `ACTIVE_PROCESS = 1` and
    // `CHILD_PROCESS_RESTRICTED` would otherwise reject with `0xC0000142` (`STATUS_DLL_INIT_FAILED`).
    let flags = CREATE_SUSPENDED | EXTENDED_STARTUPINFO_PRESENT | DETACHED_PROCESS | CREATE_UNICODE_ENVIRONMENT;
    let created = unsafe {
        CreateProcessW(
            exe_w.as_ptr(), cmdline.as_mut_ptr(), ptr::null(), ptr::null(), 1, flags,
            env_block.as_ptr().cast(), cwd_w.as_ptr(), &raw const si_ex.StartupInfo, &raw mut pi,
        )
    };
    let create_res = win_ok(created, "CreateProcessW");
    drop((attr_list, child_handles));
    create_res?;

    let (proc_guard, thread_guard) = (SendHandle(pi.hProcess), SendHandle(pi.hThread));
    let finish = (|| -> Result<SendHandle, SandboxError> {
        verify_process_token(proc_guard.0, Some(profile_sid.0), spec.network)?;
        let job = create_confined_job(spec)?;
        win_ok(unsafe { AssignProcessToJobObject(job.0, proc_guard.0) }, "AssignProcessToJobObject")?;
        if unsafe { ResumeThread(thread_guard.0) } == u32::MAX { return Err(os_err("ResumeThread")); }
        Ok(job)
    })();
    let job_guard = match finish {
        Ok(j) => j,
        Err(err) => { unsafe { TerminateProcess(proc_guard.0, 1) }; return Err(err); }
    };
    drop(thread_guard);
    let granted_rw = rw_guard.disarm();

    let stderr_buf = parent_err.map(|h| {
        let buf = Arc::new(Mutex::new(Vec::<u8>::new()));
        let out = Arc::clone(&buf);
        let mut file = unsafe { File::from_raw_handle(h.into_raw()) };
        let _ = std::thread::Builder::new().name("cloak-ac-stderr".into()).spawn(move || {
            let mut chunk = [0u8; 1024];
            while let Ok(n) = io::Read::read(&mut file, &mut chunk) {
                if n == 0 {
                    break;
                }
                let mut guard = out.lock().unwrap_or_else(|e| e.into_inner());
                if guard.len() < 8192 {
                    let take = (8192 - guard.len()).min(n);
                    guard.extend_from_slice(&chunk[..take]);
                }
            }
        });
        buf
    });

    Ok(ConfinedWinChild {
        pid: pi.dwProcessId,
        stdin: parent_in.map(|h| unsafe { File::from_raw_handle(h.into_raw()) }),
        stdout: parent_out.map(|h| unsafe { File::from_raw_handle(h.into_raw()) }),
        stderr_buf,
        inner: WinChildInner { process: proc_guard, job: job_guard, profile: spec.profile, ephemeral_rw_dirs: granted_rw, exited: None },
    })
}

pub(crate) fn assert_self_confined(expected_net: NetworkCapabilityPolicy) -> Result<(), SandboxError> {
    verify_process_token(unsafe { GetCurrentProcess() }, None, expected_net)
}

pub(crate) fn probe_support() -> AppContainerProbe {
    match ensure_profile_sid(AppContainerProfileId::ModelShareDownload) {
        Ok(_) => AppContainerProbe {
            supported: true,
            detail: "Windows AppContainer profile isolation active (per-worker SID, capability-scoped WFP, non-breakaway Job Object).".into(),
        },
        Err(err) => AppContainerProbe {
            supported: false,
            detail: format!("Windows AppContainer unavailable (blocks unisolated runs): {err}"),
        },
    }
}
