//! Windows 11 platform adapters: per-user DPAPI secret storage, Windows Hello presence,
//! Win32 system tray, clipboard-history exclusion, AppContainer + Hyper-V confinement,
//! and Win32 global hotkeys.

use crate::{
    ConfinementAdapter, ConfinementPlan, ConfinementStatus, GlobalHotkeySpec, OwnerPresenceAuth,
    OwnerPresenceResult, PlatformError, SandboxBackend, SecretVault, check_read_only_vault,
    map_hotkey_modifiers, sanitize_presence_reason,
};
#[cfg(target_os = "windows")]
use std::ffi::c_void;
use std::path::PathBuf;
#[cfg(target_os = "windows")]
use windows_sys::core::GUID as Guid;

pub const WINDOWS_APP_USER_MODEL_ID: &str = "sh.regents.cloak";
pub const WINDOWS_CONTROL_PIPE_NAME: &str = r"\\.\pipe\regents-cloak-control";

#[derive(Debug, Clone)]
pub struct WindowsDpapiVault {
    pub base_dir: PathBuf,
    pub read_only: bool,
}

impl WindowsDpapiVault {
    pub fn new(base_dir: PathBuf) -> Self {
        Self {
            base_dir,
            read_only: false,
        }
    }

    pub fn entropy(service: &str, account: &str) -> Vec<u8> {
        format!("regents-cloak/v1/{service}/{account}").into_bytes()
    }

    pub fn blob_path(&self, service: &str, account: &str) -> Result<PathBuf, PlatformError> {
        let s_short = sanitize_segment(service, 24)?;
        let a_short = sanitize_segment(account, 16)?;
        let tag = format!(
            "s:{}:{}\0a:{}:{}",
            service.len(),
            service,
            account.len(),
            account
        );
        let hash = &crate::sha256_hex(tag.as_bytes())[..32];
        Ok(self
            .base_dir
            .join(format!("{s_short}_{a_short}_{hash}.dpapi")))
    }
}

fn sanitize_segment(raw: &str, limit: usize) -> Result<String, PlatformError> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.contains("..")
        || trimmed
            .chars()
            .any(|c| c.is_control() || matches!(c, '/' | '\\'))
    {
        return Err(PlatformError::InvalidInput(
            "invalid Windows secret identifier".into(),
        ));
    }
    Ok(trimmed
        .chars()
        .take(limit)
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-') {
                c
            } else {
                '_'
            }
        })
        .collect())
}

impl SecretVault for WindowsDpapiVault {
    fn get_secret(&self, service: &str, account: &str) -> Result<Option<String>, PlatformError> {
        let path = self.blob_path(service, account)?;
        #[cfg(target_os = "windows")]
        {
            if !path.exists() {
                return Ok(None);
            }
            let raw = std::fs::read(&path)
                .map_err(|e| PlatformError::Storage(format!("DPAPI read failed: {e}")))?;
            let plain = Dpapi::Unprotect.apply(raw, Self::entropy(service, account))?;
            String::from_utf8(plain)
                .map(Some)
                .map_err(|e| PlatformError::Storage(format!("non-UTF-8 DPAPI secret: {e}")))
        }
        #[cfg(not(target_os = "windows"))]
        {
            let _ = path;
            Err(PlatformError::Unsupported("non-Windows host"))
        }
    }

    fn set_secret(&self, service: &str, account: &str, value: &str) -> Result<(), PlatformError> {
        check_read_only_vault(self.read_only, "write", "Windows DPAPI")?;
        let path = self.blob_path(service, account)?;
        #[cfg(target_os = "windows")]
        {
            std::fs::create_dir_all(&self.base_dir)
                .map_err(|e| PlatformError::Storage(format!("create DPAPI dir: {e}")))?;
            let sealed =
                Dpapi::Protect.apply(value.as_bytes().to_vec(), Self::entropy(service, account))?;
            let tmp = path.with_extension("dpapi.part");
            std::fs::write(&tmp, &sealed)
                .map_err(|e| PlatformError::Storage(format!("DPAPI temp write: {e}")))?;
            std::fs::rename(&tmp, &path)
                .map_err(|e| PlatformError::Storage(format!("DPAPI rename: {e}")))?;
            Ok(())
        }
        #[cfg(not(target_os = "windows"))]
        {
            let _ = (path, value);
            Err(PlatformError::Unsupported("non-Windows host"))
        }
    }

    fn delete_secret(&self, service: &str, account: &str) -> Result<bool, PlatformError> {
        check_read_only_vault(self.read_only, "delete", "Windows DPAPI")?;
        let path = self.blob_path(service, account)?;
        #[cfg(target_os = "windows")]
        {
            match std::fs::remove_file(&path) {
                Ok(()) => Ok(true),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
                Err(e) => Err(PlatformError::Storage(format!("DPAPI delete: {e}"))),
            }
        }
        #[cfg(not(target_os = "windows"))]
        {
            let _ = path;
            Err(PlatformError::Unsupported("non-Windows host"))
        }
    }
}

#[cfg(target_os = "windows")]
#[repr(C)]
struct CryptoApiBlob {
    cb_data: u32,
    pb_data: *mut u8,
}

#[cfg(target_os = "windows")]
#[link(name = "crypt32")]
unsafe extern "system" {
    fn CryptProtectData(
        p_in: *const CryptoApiBlob,
        descr: *const u16,
        entropy: *const CryptoApiBlob,
        reserved: *mut c_void,
        prompt: *mut c_void,
        flags: u32,
        p_out: *mut CryptoApiBlob,
    ) -> i32;
    fn CryptUnprotectData(
        p_in: *const CryptoApiBlob,
        descr: *mut *mut u16,
        entropy: *const CryptoApiBlob,
        reserved: *mut c_void,
        prompt: *mut c_void,
        flags: u32,
        p_out: *mut CryptoApiBlob,
    ) -> i32;
}

#[cfg(target_os = "windows")]
fn zeroize_bytes(buf: &mut [u8]) {
    for b in buf.iter_mut() {
        unsafe { std::ptr::write_volatile(b, 0) };
    }
    std::sync::atomic::compiler_fence(std::sync::atomic::Ordering::SeqCst);
}

#[cfg(target_os = "windows")]
enum Dpapi {
    Protect,
    Unprotect,
}

#[cfg(target_os = "windows")]
impl Dpapi {
    fn apply(self, mut input: Vec<u8>, mut entropy: Vec<u8>) -> Result<Vec<u8>, PlatformError> {
        use windows_sys::Win32::Foundation::LocalFree;
        let output = self.transform(&mut input, &mut entropy);
        zeroize_bytes(&mut input);
        zeroize_bytes(&mut entropy);
        let out = output?;
        if out.pb_data.is_null() {
            return Ok(Vec::new());
        }
        let bytes = unsafe { std::slice::from_raw_parts_mut(out.pb_data, out.cb_data as usize) };
        let result = bytes.to_vec();
        if matches!(self, Self::Unprotect) {
            zeroize_bytes(bytes);
        }
        unsafe { LocalFree(out.pb_data.cast()) };
        Ok(result)
    }

    fn transform(
        &self,
        input: &mut [u8],
        entropy: &mut [u8],
    ) -> Result<CryptoApiBlob, PlatformError> {
        use std::ptr::{null, null_mut};
        const CRYPTPROTECT_UI_FORBIDDEN: u32 = 1;
        let blob = |bytes: &mut [u8], name: &str| -> Result<CryptoApiBlob, PlatformError> {
            Ok(CryptoApiBlob {
                cb_data: u32::try_from(bytes.len())
                    .map_err(|_| PlatformError::InvalidInput(format!("{name} too large")))?,
                pb_data: if bytes.is_empty() {
                    null_mut()
                } else {
                    bytes.as_mut_ptr()
                },
            })
        };
        let protect = matches!(self, Self::Protect);
        let data = blob(input, if protect { "secret" } else { "ciphertext" })?;
        let ent = blob(entropy, "entropy")?;
        let ent_ptr = if entropy.is_empty() { null() } else { &ent };
        let mut out = CryptoApiBlob {
            cb_data: 0,
            pb_data: null_mut(),
        };
        let ok = unsafe {
            match self {
                Self::Protect => CryptProtectData(
                    &data,
                    null(),
                    ent_ptr,
                    null_mut(),
                    null_mut(),
                    CRYPTPROTECT_UI_FORBIDDEN,
                    &mut out,
                ),
                Self::Unprotect => CryptUnprotectData(
                    &data,
                    null_mut(),
                    ent_ptr,
                    null_mut(),
                    null_mut(),
                    CRYPTPROTECT_UI_FORBIDDEN,
                    &mut out,
                ),
            }
        };
        if ok == 0 || (out.pb_data.is_null() && (protect || out.cb_data != 0)) {
            return Err(match self {
                Self::Protect => PlatformError::Storage("CryptProtectData failed".into()),
                Self::Unprotect => PlatformError::StoreLocked(
                    "DPAPI decryption failed; existing secret left untouched".into(),
                ),
            });
        }
        Ok(out)
    }
}

#[derive(Debug, Default, Clone)]
pub struct WindowsHelloAuth;

/// Sanitizes and validates a Windows Hello prompt reason before passing it to WinRT.
pub fn sanitize_windows_hello_reason(reason: &str) -> Result<String, PlatformError> {
    sanitize_presence_reason(reason, "Windows Hello")
}

fn hello_unavailable(code: i32) -> PlatformError {
    PlatformError::Unavailable(match code {
        1 => "Windows Hello hardware is not present on this PC.".into(),
        2 => "Windows Hello is not configured for this Windows account.".into(),
        3 => "Windows Hello is disabled by system policy.".into(),
        4 => "Windows Hello device is busy; try again.".into(),
        other => format!("Windows Hello is unavailable (code {other})."),
    })
}

pub fn classify_windows_hello_availability(code: i32) -> Result<(), PlatformError> {
    if code == 0 {
        Ok(())
    } else {
        Err(hello_unavailable(code))
    }
}

pub fn classify_windows_hello_result(
    code: i32,
    auth_generation: u64,
) -> Result<OwnerPresenceResult, PlatformError> {
    match code {
        0 => Ok(OwnerPresenceResult {
            auth_generation,
            verified: true,
            mechanism: "windows_hello".into(),
        }),
        1..=4 => Err(hello_unavailable(code)),
        5 => Err(PlatformError::AuthDenied(
            "Windows Hello verification failed after too many attempts.".into(),
        )),
        6 => Err(PlatformError::AuthDenied(
            "Windows Hello verification was cancelled.".into(),
        )),
        other => Err(PlatformError::AuthDenied(format!(
            "Windows Hello verification did not succeed (code {other})."
        ))),
    }
}

#[cfg(target_os = "windows")]
mod windows_hello_winrt {
    use super::{Guid, classify_windows_hello_availability, classify_windows_hello_result};
    use crate::{OwnerPresenceResult, PlatformError};
    use std::ffi::{CStr, c_char, c_void};
    use std::ptr;
    use std::sync::OnceLock;
    use std::time::{Duration, Instant};

    const RO_INIT_MULTITHREADED: u32 = 1;
    const S_OK: i32 = 0;
    const S_FALSE: i32 = 1;
    const RPC_E_CHANGED_MODE: i32 = -2_147_417_850;
    const LOAD_LIBRARY_SEARCH_SYSTEM32: u32 = 0x0000_0800;
    const PROMPT_TIMEOUT: Duration = Duration::from_secs(120);

    const IID_STATICS: Guid = Guid::from_u128(0xaf4f_3f91_564c_4ddc_b8b5_9734_4762_7c65);
    const IID_INTEROP: Guid = Guid::from_u128(0x39e0_50c3_4e74_441a_8dc0_b811_04df_949c);
    const IID_ASYNC_INFO: Guid = Guid::from_u128(0x0000_0036_0000_0000_c000_0000_0000_0046);
    const IID_ASYNC_VERIFY: Guid = Guid::from_u128(0xfd59_6ffd_2318_558f_9dbe_d21d_f437_64a5);

    #[repr(C)]
    struct IUnknownVtbl {
        query_interface:
            unsafe extern "system" fn(*mut c_void, *const Guid, *mut *mut c_void) -> i32,
        _add_ref: *const c_void,
        release: unsafe extern "system" fn(*mut c_void) -> u32,
    }

    #[repr(C)]
    struct IUserConsentVerifierStaticsVtbl {
        _inspectable: [*const c_void; 6],
        check_availability_async: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> i32,
        request_verification_async:
            unsafe extern "system" fn(*mut c_void, *mut c_void, *mut *mut c_void) -> i32,
    }

    #[repr(C)]
    struct IUserConsentVerifierInteropVtbl {
        _inspectable: [*const c_void; 6],
        request_verification_for_window_async: unsafe extern "system" fn(
            *mut c_void,
            *mut c_void,
            *mut c_void,
            *const Guid,
            *mut *mut c_void,
        ) -> i32,
    }

    #[repr(C)]
    struct IAsyncInfoVtbl {
        _inspectable: [*const c_void; 6],
        _id: *const c_void,
        status: unsafe extern "system" fn(*mut c_void, *mut i32) -> i32,
        error_code: unsafe extern "system" fn(*mut c_void, *mut i32) -> i32,
        cancel: unsafe extern "system" fn(*mut c_void) -> i32,
        close: unsafe extern "system" fn(*mut c_void) -> i32,
    }

    #[repr(C)]
    struct IAsyncOperationI32Vtbl {
        _inspectable: [*const c_void; 6],
        _set_completed: *const c_void,
        _completed: *const c_void,
        get_results: unsafe extern "system" fn(*mut c_void, *mut i32) -> i32,
    }

    type RoInitFn = unsafe extern "system" fn(u32) -> i32;
    type RoUninitFn = unsafe extern "system" fn();
    type RoFactoryFn = unsafe extern "system" fn(*mut c_void, *const Guid, *mut *mut c_void) -> i32;
    type CreateStrFn = unsafe extern "system" fn(*const u16, u32, *mut *mut c_void) -> i32;
    type DeleteStrFn = unsafe extern "system" fn(*mut c_void) -> i32;

    struct CombaseApi {
        ro_init: RoInitFn,
        ro_uninit: RoUninitFn,
        ro_factory: RoFactoryFn,
        create_str: CreateStrFn,
        delete_str: DeleteStrFn,
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn LoadLibraryExW(lib_file_name: *const u16, file: *mut c_void, flags: u32) -> *mut c_void;
        fn GetProcAddress(module: *mut c_void, proc_name: *const c_char) -> *const c_void;
    }

    #[link(name = "user32")]
    unsafe extern "system" {
        fn GetForegroundWindow() -> *mut c_void;
        fn GetWindowThreadProcessId(hwnd: *mut c_void, process_id: *mut u32) -> u32;
        fn IsWindowVisible(hwnd: *mut c_void) -> i32;
        fn EnumWindows(
            enum_func: unsafe extern "system" fn(*mut c_void, isize) -> i32,
            lparam: isize,
        ) -> i32;
    }

    unsafe fn vtbl<T>(ptr: *mut c_void) -> &'static T {
        unsafe { &*(*ptr.cast::<*const T>()) }
    }

    fn combase_api() -> Result<&'static CombaseApi, PlatformError> {
        static API: OnceLock<Result<CombaseApi, String>> = OnceLock::new();
        API.get_or_init(|| {
            let dll: Vec<u16> = "combase.dll\0".encode_utf16().collect();
            let module = unsafe {
                LoadLibraryExW(dll.as_ptr(), ptr::null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32)
            };
            if module.is_null() {
                return Err("combase.dll WinRT runtime is unavailable on this PC.".into());
            }
            let load = |name: &CStr| -> Result<*const c_void, String> {
                let p = unsafe { GetProcAddress(module, name.as_ptr()) };
                if p.is_null() {
                    Err(format!("combase.dll missing WinRT export {name:?}"))
                } else {
                    Ok(p)
                }
            };
            macro_rules! load_fn {
                ($sym:expr, $ty:ty) => {
                    std::mem::transmute::<*const c_void, $ty>(load($sym)?)
                };
            }
            unsafe {
                Ok(CombaseApi {
                    ro_init: load_fn!(c"RoInitialize", RoInitFn),
                    ro_uninit: load_fn!(c"RoUninitialize", RoUninitFn),
                    ro_factory: load_fn!(c"RoGetActivationFactory", RoFactoryFn),
                    create_str: load_fn!(c"WindowsCreateString", CreateStrFn),
                    delete_str: load_fn!(c"WindowsDeleteString", DeleteStrFn),
                })
            }
        })
        .as_ref()
        .map_err(|msg| PlatformError::Unavailable(msg.clone()))
    }

    fn hresult_error(message: &str, hr: i32) -> PlatformError {
        PlatformError::Unavailable(format!("{message} (HRESULT 0x{:08x}).", hr as u32))
    }

    struct RoInitGuard(Option<unsafe extern "system" fn()>);
    impl Drop for RoInitGuard {
        fn drop(&mut self) {
            if let Some(uninit) = self.0 {
                unsafe { uninit() };
            }
        }
    }

    struct OwnedHString {
        raw: *mut c_void,
        delete_fn: unsafe extern "system" fn(*mut c_void) -> i32,
    }

    impl OwnedHString {
        fn new(api: &CombaseApi, text: &str) -> Result<Self, PlatformError> {
            let utf16: Vec<u16> = text.encode_utf16().collect();
            let len = u32::try_from(utf16.len())
                .map_err(|_| PlatformError::InvalidInput("Windows Hello text too long".into()))?;
            let mut raw = ptr::null_mut();
            let hr = unsafe { (api.create_str)(utf16.as_ptr(), len, &mut raw) };
            if hr < 0 {
                return Err(hresult_error("WindowsCreateString failed", hr));
            }
            Ok(Self {
                raw,
                delete_fn: api.delete_str,
            })
        }
    }

    impl Drop for OwnedHString {
        fn drop(&mut self) {
            if !self.raw.is_null() {
                unsafe { (self.delete_fn)(self.raw) };
            }
        }
    }

    struct ComPtr(*mut c_void);

    impl ComPtr {
        fn from_call(call: impl FnOnce(*mut *mut c_void) -> i32) -> Result<Self, i32> {
            let mut out = ptr::null_mut();
            let hr = call(&mut out);
            if hr < 0 || out.is_null() {
                Err(hr)
            } else {
                Ok(Self(out))
            }
        }

        fn query_interface(&self, iid: &Guid) -> Result<ComPtr, i32> {
            let v = unsafe { vtbl::<IUnknownVtbl>(self.0) };
            Self::from_call(|out| unsafe { (v.query_interface)(self.0, iid, out) })
        }
    }

    impl Drop for ComPtr {
        fn drop(&mut self) {
            if !self.0.is_null() {
                let v = unsafe { vtbl::<IUnknownVtbl>(self.0) };
                unsafe { (v.release)(self.0) };
            }
        }
    }

    unsafe extern "system" fn enum_process_window(hwnd: *mut c_void, lparam: isize) -> i32 {
        let state = unsafe { &mut *(lparam as *mut (u32, *mut c_void)) };
        let mut pid = 0u32;
        unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
        if pid == state.0 && unsafe { IsWindowVisible(hwnd) } != 0 {
            state.1 = hwnd;
            0
        } else {
            1
        }
    }

    fn find_cloak_window_hwnd() -> *mut c_void {
        let my_pid = std::process::id();
        let fg = unsafe { GetForegroundWindow() };
        if !fg.is_null() {
            let mut fg_pid = 0u32;
            unsafe { GetWindowThreadProcessId(fg, &mut fg_pid) };
            if fg_pid == my_pid {
                return fg;
            }
        }
        let mut state = (my_pid, ptr::null_mut::<c_void>());
        unsafe { EnumWindows(enum_process_window, ptr::from_mut(&mut state) as isize) };
        if state.1.is_null() { fg } else { state.1 }
    }

    fn await_async_operation_i32(op: &ComPtr, label: &str) -> Result<i32, PlatformError> {
        let failed = |what: &str, hr| hresult_error(&format!("Windows Hello {label} {what}"), hr);
        let info = op
            .query_interface(&IID_ASYNC_INFO)
            .map_err(|hr| failed("missing IAsyncInfo", hr))?;
        let iv = unsafe { vtbl::<IAsyncInfoVtbl>(info.0) };
        let deadline = Instant::now() + PROMPT_TIMEOUT;
        let outcome = loop {
            let mut status = 0;
            let hr = unsafe { (iv.status)(info.0, &mut status) };
            if hr < 0 {
                break Err(failed("status query failed", hr));
            }
            match status {
                0 if Instant::now() >= deadline => {
                    let _ = unsafe { (iv.cancel)(info.0) };
                    break Err(PlatformError::AuthDenied(
                        "Windows Hello verification timed out.".into(),
                    ));
                }
                0 => std::thread::sleep(Duration::from_millis(25)),
                1 => {
                    let ov = unsafe { vtbl::<IAsyncOperationI32Vtbl>(op.0) };
                    let mut result = -1;
                    let hr = unsafe { (ov.get_results)(op.0, &mut result) };
                    break if hr < 0 {
                        Err(failed("result failed", hr))
                    } else {
                        Ok(result)
                    };
                }
                2 => {
                    break Err(PlatformError::AuthDenied(
                        "Windows Hello verification was cancelled.".into(),
                    ));
                }
                3 => {
                    let mut err_hr = 0;
                    let _ = unsafe { (iv.error_code)(info.0, &mut err_hr) };
                    break Err(failed("failed", err_hr));
                }
                other => {
                    break Err(PlatformError::Unavailable(format!(
                        "Windows Hello {label} returned unexpected async status {other}."
                    )));
                }
            }
        };
        let _ = unsafe { (iv.close)(info.0) };
        outcome
    }

    pub(super) fn verify_windows_hello(
        reason: &str,
        auth_generation: u64,
    ) -> Result<OwnerPresenceResult, PlatformError> {
        let api = combase_api()?;
        let hr = unsafe { (api.ro_init)(RO_INIT_MULTITHREADED) };
        let _ro = match hr {
            S_OK | S_FALSE => RoInitGuard(Some(api.ro_uninit)),
            RPC_E_CHANGED_MODE => RoInitGuard(None),
            _ => return Err(hresult_error("Windows Runtime initialization failed", hr)),
        };
        let class_id =
            OwnedHString::new(api, "Windows.Security.Credentials.UI.UserConsentVerifier")?;
        let statics = ComPtr::from_call(|out| unsafe {
            (api.ro_factory)(class_id.raw, &IID_STATICS, out)
        })
        .map_err(|hr| hresult_error("Windows Hello UserConsentVerifier is unavailable", hr))?;
        let sv = unsafe { vtbl::<IUserConsentVerifierStaticsVtbl>(statics.0) };
        let avail_op =
            ComPtr::from_call(|out| unsafe { (sv.check_availability_async)(statics.0, out) })
                .map_err(|hr| hresult_error("Windows Hello availability check failed", hr))?;
        classify_windows_hello_availability(await_async_operation_i32(
            &avail_op,
            "availability check",
        )?)?;
        let msg = OwnedHString::new(api, reason)?;
        let hwnd = find_cloak_window_hwnd();
        let verify_op = if !hwnd.is_null()
            && let Ok(interop) = statics.query_interface(&IID_INTEROP)
        {
            let iv = unsafe { vtbl::<IUserConsentVerifierInteropVtbl>(interop.0) };
            ComPtr::from_call(|out| unsafe {
                (iv.request_verification_for_window_async)(
                    interop.0,
                    hwnd,
                    msg.raw,
                    &IID_ASYNC_VERIFY,
                    out,
                )
            })
        } else {
            ComPtr::from_call(|out| unsafe {
                (sv.request_verification_async)(statics.0, msg.raw, out)
            })
        }
        .map_err(|hr| hresult_error("Windows Hello prompt failed to open", hr))?;
        classify_windows_hello_result(
            await_async_operation_i32(&verify_op, "owner verification")?,
            auth_generation,
        )
    }
}

impl OwnerPresenceAuth for WindowsHelloAuth {
    fn verify_presence(
        &self,
        reason: &str,
        auth_generation: u64,
    ) -> Result<OwnerPresenceResult, PlatformError> {
        let prompt = sanitize_windows_hello_reason(reason)?;
        #[cfg(target_os = "windows")]
        {
            windows_hello_winrt::verify_windows_hello(&prompt, auth_generation)
        }
        #[cfg(not(target_os = "windows"))]
        {
            let _ = (prompt, auth_generation);
            Err(PlatformError::Unsupported("non-Windows host"))
        }
    }
}

crate::impl_owned_clipboard_guard!(WindowsClipboardGuard);

#[derive(Debug, Default, Clone)]
pub struct WindowsConfinementAdapter;

impl ConfinementAdapter for WindowsConfinementAdapter {
    fn probe_status(&self) -> ConfinementStatus {
        let is_win = cfg!(target_os = "windows");
        ConfinementStatus {
            backend: SandboxBackend::WindowsAppContainer,
            available: is_win,
            enforces_child_death_signal: is_win,
            network_isolation_supported: is_win,
            vm_hypervisor_label: "Hyper-V HCS + AF_HYPERV (Windows 11 x64)".into(),
            summary: if is_win {
                "Windows AppContainer + KILL_ON_JOB_CLOSE Job Objects active."
            } else {
                "Windows AppContainer inactive on this host OS."
            }
            .into(),
        }
    }

    fn validate_plan(&self, plan: &ConfinementPlan) -> Result<(), PlatformError> {
        if plan.worker_name.trim().is_empty() {
            return Err(PlatformError::InvalidInput("worker name required".into()));
        }
        Ok(())
    }
}

const WIN_NAMED_VKS: &[(&str, u32)] = &[
    ("space", 0x20),
    ("enter", 0x0D),
    ("tab", 0x09),
    ("escape", 0x1B),
    ("backspace", 0x08),
    ("delete", 0x2E),
    ("left", 0x25),
    ("up", 0x26),
    ("right", 0x27),
    ("down", 0x28),
    (";", 0xBA),
    ("=", 0xBB),
    (",", 0xBC),
    ("-", 0xBD),
    (".", 0xBE),
    ("/", 0xBF),
    ("`", 0xC0),
    ("[", 0xDB),
    ("\\", 0xDC),
    ("]", 0xDD),
    ("'", 0xDE),
];

/// Converts a validated `GlobalHotkeySpec` into Win32 `(fsModifiers, vk)`.
pub fn windows_virtual_key_for_spec(spec: &GlobalHotkeySpec) -> Result<(u32, u32), PlatformError> {
    let (key, mods) = map_hotkey_modifiers(spec, [0x0008, 0x0004, 0x0001, 0x0002], "Windows")?;
    let vk = if let [b @ (b'a'..=b'z' | b'0'..=b'9')] = key.as_bytes() {
        u32::from(b.to_ascii_uppercase())
    } else if let Some(num) = key
        .strip_prefix('f')
        .and_then(|s| s.parse::<u32>().ok())
        .filter(|n| (1..=24).contains(n))
    {
        0x70 + (num - 1)
    } else {
        WIN_NAMED_VKS
            .iter()
            .find_map(|&(k, code)| (k == key).then_some(code))
            .ok_or_else(|| {
                PlatformError::InvalidInput(format!(
                    "key '{key}' cannot be bound as a Windows global hotkey"
                ))
            })?
    };
    Ok((mods, vk))
}

#[cfg(target_os = "windows")]
#[repr(C)]
#[derive(Default)]
struct Point {
    x: i32,
    y: i32,
}

#[cfg(target_os = "windows")]
#[repr(C)]
#[derive(Default)]
struct WinMsg {
    _hwnd: *mut c_void,
    message: u32,
    w_param: usize,
    _l_param: isize,
    _time: u32,
    _pt: Point,
}

#[cfg(target_os = "windows")]
#[link(name = "user32")]
unsafe extern "system" {
    fn GetMessageW(
        lp_msg: *mut WinMsg,
        hwnd: *mut c_void,
        w_msg_filter_min: u32,
        w_msg_filter_max: u32,
    ) -> i32;
}

#[cfg(target_os = "windows")]
mod windows_hotkeys {
    use super::{GetMessageW, WinMsg, windows_virtual_key_for_spec};
    use crate::hotkey_worker::{
        CmdQueue, HotkeyCmd, HotkeySnapshot, HotkeyWake, WorkerHandle, pop_cmd, snap_clear,
        snap_insert, snap_remove,
    };
    use crate::{
        GlobalHotkeyBackendStatus, GlobalHotkeyEvent, GlobalHotkeyRegistry, GlobalHotkeyScope,
        GlobalHotkeySpec, HotkeyEventCallback, PlatformError, check_hotkey_conflict, hotkey_status,
    };
    use std::collections::BTreeMap;
    use std::ffi::c_void;
    use std::ptr;
    use std::sync::{Arc, mpsc};

    const WM_HOTKEY: u32 = 0x0312;
    const WM_APP_CMD: u32 = 0x8001;
    const MOD_NOREPEAT: u32 = 0x4000;
    const ERROR_HOTKEY_ALREADY_REGISTERED: u32 = 1409;

    #[link(name = "user32")]
    unsafe extern "system" {
        fn RegisterHotKey(hwnd: *mut c_void, id: i32, fs_modifiers: u32, vk: u32) -> i32;
        fn UnregisterHotKey(hwnd: *mut c_void, id: i32) -> i32;
        fn PeekMessageW(
            lp_msg: *mut WinMsg,
            hwnd: *mut c_void,
            w_msg_filter_min: u32,
            w_msg_filter_max: u32,
            w_remove_msg: u32,
        ) -> i32;
        fn PostThreadMessageW(id_thread: u32, msg: u32, w_param: usize, l_param: isize) -> i32;
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentThreadId() -> u32;
        fn GetLastError() -> u32;
    }

    struct RegisteredWinHotkey {
        id: i32,
        native: (u32, u32),
        spec: GlobalHotkeySpec,
    }

    struct WinThreadWake(u32);

    impl HotkeyWake for WinThreadWake {
        fn is_alive(&self) -> bool {
            self.0 != 0
        }

        fn wake(&self) -> Result<(), PlatformError> {
            if unsafe { PostThreadMessageW(self.0, WM_APP_CMD, 0, 0) } == 0 {
                return Err(PlatformError::Unavailable(
                    "Failed to signal Windows global hotkey message loop".into(),
                ));
            }
            Ok(())
        }
    }

    pub struct WindowsGlobalHotkeyBackend {
        thread_id: u32,
        worker: WorkerHandle<(u32, u32), WinThreadWake>,
    }

    impl WindowsGlobalHotkeyBackend {
        pub fn new(callback: HotkeyEventCallback) -> Self {
            let queue = CmdQueue::default();
            let snapshot = HotkeySnapshot::default();
            let (ready_tx, ready_rx) = mpsc::sync_channel::<u32>(1);
            let (q_w, s_w) = (Arc::clone(&queue), Arc::clone(&snapshot));
            let thread = std::thread::Builder::new()
                .name("cloak-win32-hotkeys".into())
                .spawn(move || run_win32_hotkey_pump(q_w, s_w, callback, ready_tx))
                .ok();
            let thread_id = if thread.is_some() {
                ready_rx.recv().unwrap_or(0)
            } else {
                0
            };
            Self {
                thread_id,
                worker: WorkerHandle::new(
                    WinThreadWake(thread_id),
                    queue,
                    snapshot,
                    thread,
                    "Windows",
                ),
            }
        }

        pub fn status(&self) -> GlobalHotkeyBackendStatus {
            if self.thread_id == 0 {
                hotkey_status(
                    GlobalHotkeyScope::InAppOnly,
                    "Win32 RegisterHotKey",
                    "In-app only (Win32 pump unavailable)",
                    "Windows global hotkey thread could not start; shortcuts work inside Cloak windows only.",
                )
            } else {
                hotkey_status(
                    GlobalHotkeyScope::Global,
                    "Win32 RegisterHotKey",
                    "Global (Windows Win32)",
                    "Active across all desktop windows via Win32 RegisterHotKey.",
                )
            }
        }
    }

    fn run_win32_hotkey_pump(
        queue: CmdQueue<(u32, u32)>,
        snapshot: HotkeySnapshot,
        callback: HotkeyEventCallback,
        ready_tx: mpsc::SyncSender<u32>,
    ) {
        let mut msg = WinMsg::default();
        unsafe { PeekMessageW(&mut msg, ptr::null_mut(), 0, 0, 0) };
        let _ = ready_tx.send(unsafe { GetCurrentThreadId() });

        let mut next_id = 1i32;
        let mut bindings: BTreeMap<String, RegisteredWinHotkey> = BTreeMap::new();
        let mut id_to_action: BTreeMap<i32, String> = BTreeMap::new();

        'pump: while unsafe { GetMessageW(&mut msg, ptr::null_mut(), 0, 0) } > 0 {
            if msg.message == WM_HOTKEY {
                if let Some(action_id) = id_to_action.get(&(msg.w_param as i32)).cloned() {
                    callback(GlobalHotkeyEvent { action_id });
                }
                continue;
            }
            if msg.message != WM_APP_CMD {
                continue;
            }
            while let Some(cmd) = pop_cmd(&queue) {
                match cmd {
                    HotkeyCmd::Register {
                        spec,
                        native,
                        reply,
                    } => {
                        let res = handle_win_register(
                            &mut next_id,
                            &mut bindings,
                            &mut id_to_action,
                            &snapshot,
                            spec,
                            native,
                        );
                        let _ = reply.send(res);
                    }
                    HotkeyCmd::Unregister { action_id, reply } => {
                        let removed = if let Some(prev) = bindings.remove(&action_id) {
                            id_to_action.remove(&prev.id);
                            unsafe { UnregisterHotKey(ptr::null_mut(), prev.id) };
                            snap_remove(&snapshot, &action_id);
                            true
                        } else {
                            false
                        };
                        let _ = reply.send(Ok(removed));
                    }
                    HotkeyCmd::Shutdown => break 'pump,
                }
            }
        }
        for (_, entry) in bindings {
            unsafe { UnregisterHotKey(ptr::null_mut(), entry.id) };
        }
        snap_clear(&snapshot);
    }

    fn handle_win_register(
        next_id: &mut i32,
        bindings: &mut BTreeMap<String, RegisteredWinHotkey>,
        id_to_action: &mut BTreeMap<i32, String>,
        snapshot: &HotkeySnapshot,
        spec: GlobalHotkeySpec,
        native: (u32, u32),
    ) -> Result<(), PlatformError> {
        check_hotkey_conflict(bindings.iter().map(|(id, b)| (id, &b.spec)), &spec)?;
        if let Some(cur) = bindings.get_mut(&spec.action_id)
            && cur.native == native
        {
            cur.spec = spec.clone();
            snap_insert(snapshot, spec);
            return Ok(());
        }
        const MAX_ID: i32 = 0xBFFE;
        let fresh_id = (0..MAX_ID)
            .find_map(|_| {
                let candidate = *next_id;
                *next_id = candidate % MAX_ID + 1;
                (!id_to_action.contains_key(&candidate)).then_some(candidate)
            })
            .ok_or_else(|| {
                PlatformError::Unavailable("Windows global hotkey ID table exhausted".into())
            })?;
        let (mods, vk) = native;
        if unsafe { RegisterHotKey(ptr::null_mut(), fresh_id, mods | MOD_NOREPEAT, vk) } == 0 {
            let code = unsafe { GetLastError() };
            let msg = if code == ERROR_HOTKEY_ALREADY_REGISTERED {
                format!(
                    "Shortcut '{}' is already registered by Windows or another app (error {code}).",
                    spec.display_keys
                )
            } else {
                format!(
                    "Windows refused global shortcut '{}' (Win32 error {code}).",
                    spec.display_keys
                )
            };
            return Err(PlatformError::InvalidInput(msg));
        }
        if let Some(prev) = bindings.insert(
            spec.action_id.clone(),
            RegisteredWinHotkey {
                id: fresh_id,
                native,
                spec: spec.clone(),
            },
        ) {
            id_to_action.remove(&prev.id);
            unsafe { UnregisterHotKey(ptr::null_mut(), prev.id) };
        }
        id_to_action.insert(fresh_id, spec.action_id.clone());
        snap_insert(snapshot, spec);
        Ok(())
    }

    impl GlobalHotkeyRegistry for WindowsGlobalHotkeyBackend {
        fn register(&self, spec: GlobalHotkeySpec) -> Result<(), PlatformError> {
            self.worker.register(spec, windows_virtual_key_for_spec)
        }

        fn unregister(&self, action_id: &str) -> Result<bool, PlatformError> {
            self.worker.unregister(action_id)
        }

        fn active_hotkeys(&self) -> Vec<GlobalHotkeySpec> {
            self.worker.active_hotkeys()
        }
    }
}

#[cfg(target_os = "windows")]
pub use windows_hotkeys::WindowsGlobalHotkeyBackend;

#[cfg(target_os = "windows")]
mod windows_native_shell {
    use super::{GetMessageW, Guid, Point, WinMsg};
    use crate::{
        NativeTrayConfig, PlatformError, TrayAction, TrayBackend, TrayEventCallback, TrayMenuState,
        TrayStatus, await_worker_ready, build_native_tray_menu, draw_regents_crown,
        format_tray_door_status, wait_child_bounded,
    };
    use std::collections::{BTreeMap, VecDeque};
    use std::ffi::c_void;
    use std::os::windows::process::CommandExt as _;
    use std::path::PathBuf;
    use std::process::{Command, Stdio};
    use std::ptr;
    use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex, OnceLock, mpsc};
    use std::thread::JoinHandle;
    use std::time::Duration;

    const WM_NULL: u32 = 0x0000;
    const WM_CANCELMODE: u32 = 0x001F;
    const WM_CONTEXTMENU: u32 = 0x007B;
    const WM_LBUTTONUP: u32 = 0x0202;
    const WM_RBUTTONUP: u32 = 0x0205;
    const WM_TRAY_ICON: u32 = 0x8002;
    const WM_APP_UPDATE: u32 = 0x8003;
    const WM_APP_BALLOON: u32 = 0x8004;
    const WM_APP_QUIT: u32 = 0x8005;
    const NIM_ADD: u32 = 0;
    const NIM_MODIFY: u32 = 1;
    const NIM_DELETE: u32 = 2;
    const NIF_MESSAGE: u32 = 0x01;
    const NIF_ICON: u32 = 0x02;
    const NIF_TIP: u32 = 0x04;
    const NIF_INFO: u32 = 0x10;
    const NIIF_INFO: u32 = 0x01;
    const NIIF_NOSOUND: u32 = 0x10;
    const MF_STRING: u32 = 0x0000;
    const MF_GRAYED: u32 = 0x0001;
    const MF_SEPARATOR: u32 = 0x0800;
    const TPM_FLAGS: u32 = 0x0002 | 0x0008 | 0x0020 | 0x0080 | 0x0100;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    #[repr(C)]
    struct WndClassW {
        _style: u32,
        _lpfn_wnd_proc: unsafe extern "system" fn(*mut c_void, u32, usize, isize) -> isize,
        _cb_cls_extra: i32,
        _cb_wnd_extra: i32,
        _h_instance: *mut c_void,
        _h_icon: *mut c_void,
        _h_cursor: *mut c_void,
        _hbr_background: *mut c_void,
        _lpsz_menu_name: *const u16,
        _lpsz_class_name: *const u16,
    }

    #[repr(C)]
    struct NotifyIconDataW {
        _cb_size: u32,
        _h_wnd: *mut c_void,
        _u_id: u32,
        _u_flags: u32,
        _u_callback_message: u32,
        _h_icon: *mut c_void,
        sz_tip: [u16; 128],
        _dw_state: u32,
        _dw_state_mask: u32,
        sz_info: [u16; 256],
        _u_timeout_or_version: u32,
        sz_info_title: [u16; 64],
        _dw_info_flags: u32,
        _guid_item: Guid,
        _h_balloon_icon: *mut c_void,
    }

    impl NotifyIconDataW {
        fn new(hwnd: *mut c_void, u_id: u32, flags: u32) -> Self {
            let mut nid: Self = unsafe { std::mem::zeroed() };
            nid._cb_size = std::mem::size_of::<Self>() as u32;
            nid._h_wnd = hwnd;
            nid._u_id = u_id;
            nid._u_flags = flags;
            nid._u_callback_message = WM_TRAY_ICON;
            nid._u_timeout_or_version = 5000;
            nid
        }
    }

    #[link(name = "user32")]
    unsafe extern "system" {
        fn RegisterClassW(lp_wnd_class: *const WndClassW) -> u16;
        fn UnregisterClassW(lp_class_name: *const u16, h_instance: *mut c_void) -> i32;
        fn CreateWindowExW(
            dw_ex_style: u32,
            lp_class_name: *const u16,
            lp_window_name: *const u16,
            dw_style: u32,
            x: i32,
            y: i32,
            n_width: i32,
            n_height: i32,
            h_wnd_parent: *mut c_void,
            h_menu: *mut c_void,
            h_instance: *mut c_void,
            lp_param: *mut c_void,
        ) -> *mut c_void;
        fn DestroyWindow(h_wnd: *mut c_void) -> i32;
        fn DefWindowProcW(h_wnd: *mut c_void, msg: u32, w_param: usize, l_param: isize) -> isize;
        fn TranslateMessage(lp_msg: *const WinMsg) -> i32;
        fn DispatchMessageW(lp_msg: *const WinMsg) -> isize;
        fn PostMessageW(h_wnd: *mut c_void, msg: u32, w_param: usize, l_param: isize) -> i32;
        fn PostQuitMessage(n_exit_code: i32);
        fn CreateIcon(
            h_instance: *mut c_void,
            width: i32,
            height: i32,
            planes: u8,
            bits_per_pixel: u8,
            and_bits: *const u8,
            xor_bits: *const u8,
        ) -> *mut c_void;
        fn DestroyIcon(h_icon: *mut c_void) -> i32;
        fn LoadIconW(h_instance: *mut c_void, lp_icon_name: *const u16) -> *mut c_void;
        fn CreatePopupMenu() -> *mut c_void;
        fn AppendMenuW(
            h_menu: *mut c_void,
            u_flags: u32,
            u_id_new_item: usize,
            lp_new_item: *const u16,
        ) -> i32;
        fn TrackPopupMenuEx(
            h_menu: *mut c_void,
            u_flags: u32,
            x: i32,
            y: i32,
            hwnd: *mut c_void,
            lptpm: *const c_void,
        ) -> i32;
        fn DestroyMenu(h_menu: *mut c_void) -> i32;
        fn GetCursorPos(lp_point: *mut Point) -> i32;
        fn SetForegroundWindow(h_wnd: *mut c_void) -> i32;
    }

    #[link(name = "shell32")]
    unsafe extern "system" {
        fn Shell_NotifyIconW(dw_message: u32, lp_data: *const NotifyIconDataW) -> i32;
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetModuleHandleW(lp_module_name: *const u16) -> *mut c_void;
    }

    struct WinTrayShared {
        u_id: u32,
        adapter_tooltip: String,
        is_dev: bool,
        stopping: AtomicBool,
        callback: TrayEventCallback,
        state: Mutex<TrayMenuState>,
        balloons: Mutex<VecDeque<(String, String, bool)>>,
    }

    static CLASS_SEQ: AtomicU32 = AtomicU32::new(1);
    static ACTIVE_TRAY_HWND: AtomicUsize = AtomicUsize::new(0);

    fn tray_map() -> &'static Mutex<BTreeMap<usize, Arc<WinTrayShared>>> {
        static MAP: OnceLock<Mutex<BTreeMap<usize, Arc<WinTrayShared>>>> = OnceLock::new();
        MAP.get_or_init(|| Mutex::new(BTreeMap::new()))
    }

    fn to_wide_z(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn copy_wide_trunc(dst: &mut [u16], src: &str) {
        dst.fill(0);
        let Some(max) = dst.len().checked_sub(1) else {
            return;
        };
        let mut idx = 0;
        let mut buf = [0u16; 2];
        for ch in src.chars() {
            let enc = ch.encode_utf16(&mut buf);
            if idx + enc.len() > max {
                break;
            }
            dst[idx..idx + enc.len()].copy_from_slice(enc);
            idx += enc.len();
        }
    }

    fn format_tooltip(shared: &WinTrayShared, state: &TrayMenuState) -> String {
        let (door_line, _) = format_tray_door_status(state);
        let suffix = if shared.is_dev { " (Dev)" } else { "" };
        format!("{}{suffix} · {door_line}", shared.adapter_tooltip)
    }

    fn show_tray_popup_menu(hwnd: *mut c_void, shared: &WinTrayShared) {
        let snapshot = shared.state.lock().map(|g| g.clone()).unwrap_or_default();
        let hmenu = unsafe { CreatePopupMenu() };
        if hmenu.is_null() {
            return;
        }
        for entry in build_native_tray_menu(&snapshot, false) {
            if entry.is_separator {
                unsafe { AppendMenuW(hmenu, MF_SEPARATOR, 0, ptr::null()) };
            } else {
                let wide = to_wide_z(&entry.label);
                let flags = MF_STRING | if entry.enabled { 0 } else { MF_GRAYED };
                unsafe { AppendMenuW(hmenu, flags, entry.tag as usize, wide.as_ptr()) };
            }
        }
        let mut pt = Point::default();
        let cmd = unsafe {
            GetCursorPos(&mut pt);
            SetForegroundWindow(hwnd);
            let c = TrackPopupMenuEx(hmenu, TPM_FLAGS, pt.x, pt.y, hwnd, ptr::null());
            PostMessageW(hwnd, WM_NULL, 0, 0);
            DestroyMenu(hmenu);
            c
        };
        if cmd > 0
            && !shared.stopping.load(Ordering::SeqCst)
            && let Some(action) = TrayAction::from_tag(cmd as isize)
        {
            (shared.callback)(action);
        }
    }

    unsafe extern "system" fn tray_wnd_proc(
        hwnd: *mut c_void,
        msg: u32,
        w_param: usize,
        l_param: isize,
    ) -> isize {
        let handled = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let Some(shared) = tray_map()
                .lock()
                .ok()
                .and_then(|m| m.get(&(hwnd as usize)).cloned())
            else {
                return false;
            };
            match msg {
                WM_TRAY_ICON => {
                    let ev = (l_param as u32) & 0xFFFF;
                    if matches!(ev, WM_RBUTTONUP | WM_LBUTTONUP | WM_CONTEXTMENU) {
                        show_tray_popup_menu(hwnd, &shared);
                    }
                    true
                }
                WM_APP_UPDATE => {
                    let snapshot = shared.state.lock().map(|g| g.clone()).unwrap_or_default();
                    let mut nid = NotifyIconDataW::new(hwnd, shared.u_id, NIF_TIP);
                    copy_wide_trunc(&mut nid.sz_tip, &format_tooltip(&shared, &snapshot));
                    unsafe { Shell_NotifyIconW(NIM_MODIFY, &nid) };
                    true
                }
                WM_APP_BALLOON => {
                    while let Some((title, body, play_sound)) =
                        shared.balloons.lock().ok().and_then(|mut q| q.pop_front())
                    {
                        let mut nid = NotifyIconDataW::new(hwnd, shared.u_id, NIF_INFO);
                        nid._dw_info_flags = NIIF_INFO | if play_sound { 0 } else { NIIF_NOSOUND };
                        copy_wide_trunc(&mut nid.sz_info_title, &title);
                        let info = [body.as_str(), title.as_str(), " "]
                            .into_iter()
                            .find(|s| !s.is_empty())
                            .unwrap_or(" ");
                        copy_wide_trunc(&mut nid.sz_info, info);
                        unsafe { Shell_NotifyIconW(NIM_MODIFY, &nid) };
                    }
                    true
                }
                WM_APP_QUIT => {
                    unsafe { PostQuitMessage(0) };
                    true
                }
                _ => false,
            }
        }))
        .unwrap_or(false);
        if handled {
            0
        } else {
            unsafe { DefWindowProcW(hwnd, msg, w_param, l_param) }
        }
    }

    fn regents_crown_icon(hinst: *mut c_void) -> *mut c_void {
        let mut and_mask = [0xffu8; 32 * 4];
        let mut bgra = [[0u8; 4]; 32 * 32];
        draw_regents_crown(1, 7, 5, 6, |x, y| {
            and_mask[y * 4 + x / 8] &= !(0x80 >> (x % 8));
            bgra[y * 32 + x] = [255; 4];
        });
        unsafe {
            CreateIcon(
                hinst,
                32,
                32,
                1,
                32,
                and_mask.as_ptr(),
                bgra.as_ptr().cast(),
            )
        }
    }

    fn run_win32_tray_pump(
        shared: Arc<WinTrayShared>,
        ready_tx: mpsc::SyncSender<Result<usize, String>>,
    ) {
        let hinst = unsafe { GetModuleHandleW(ptr::null()) };
        let seq = CLASS_SEQ.fetch_add(1, Ordering::Relaxed);
        let class_name = to_wide_z(&format!("CloakTrayWnd_{}_{seq}", std::process::id()));
        let wc = WndClassW {
            _style: 0,
            _lpfn_wnd_proc: tray_wnd_proc,
            _cb_cls_extra: 0,
            _cb_wnd_extra: 0,
            _h_instance: hinst,
            _h_icon: ptr::null_mut(),
            _h_cursor: ptr::null_mut(),
            _hbr_background: ptr::null_mut(),
            _lpsz_menu_name: ptr::null(),
            _lpsz_class_name: class_name.as_ptr(),
        };
        if unsafe { RegisterClassW(&wc) } == 0 {
            let _ = ready_tx.send(Err("Win32 RegisterClassW failed for tray window.".into()));
            return;
        }
        let hwnd_message = ptr::without_provenance_mut((-3_isize) as usize);
        let hwnd = unsafe {
            CreateWindowExW(
                0,
                class_name.as_ptr(),
                class_name.as_ptr(),
                0,
                0,
                0,
                0,
                0,
                hwnd_message,
                ptr::null_mut(),
                hinst,
                ptr::null_mut(),
            )
        };
        if hwnd.is_null() {
            unsafe { UnregisterClassW(class_name.as_ptr(), hinst) };
            let _ = ready_tx.send(Err("Win32 CreateWindowExW failed for tray window.".into()));
            return;
        }
        let hwnd_raw = hwnd as usize;
        if let Ok(mut m) = tray_map().lock() {
            m.insert(hwnd_raw, Arc::clone(&shared));
        }
        let init_state = shared.state.lock().map(|g| g.clone()).unwrap_or_default();
        let mut nid = NotifyIconDataW::new(hwnd, shared.u_id, NIF_MESSAGE | NIF_ICON | NIF_TIP);
        nid._h_icon = regents_crown_icon(hinst);
        let owned_icon = !nid._h_icon.is_null();
        if !owned_icon {
            nid._h_icon = unsafe { LoadIconW(ptr::null_mut(), ptr::without_provenance(32512)) };
        }
        copy_wide_trunc(&mut nid.sz_tip, &format_tooltip(&shared, &init_state));
        let added = unsafe { Shell_NotifyIconW(NIM_ADD, &nid) };
        let cleanup = |delete_icon: bool| {
            shared.stopping.store(true, Ordering::SeqCst);
            let _ =
                ACTIVE_TRAY_HWND.compare_exchange(hwnd_raw, 0, Ordering::SeqCst, Ordering::SeqCst);
            if delete_icon {
                let del = NotifyIconDataW::new(hwnd, shared.u_id, 0);
                unsafe { Shell_NotifyIconW(NIM_DELETE, &del) };
            }
            if owned_icon {
                unsafe { DestroyIcon(nid._h_icon) };
            }
            if let Ok(mut m) = tray_map().lock() {
                m.remove(&hwnd_raw);
            }
            unsafe {
                DestroyWindow(hwnd);
                UnregisterClassW(class_name.as_ptr(), hinst);
            }
        };
        if added == 0 || shared.stopping.load(Ordering::SeqCst) {
            cleanup(added != 0);
            let _ = ready_tx.send(Err("Win32 Shell_NotifyIconW(NIM_ADD) failed.".into()));
            return;
        }
        if ready_tx.send(Ok(hwnd_raw)).is_err() || shared.stopping.load(Ordering::SeqCst) {
            cleanup(true);
            return;
        }
        let _ = ACTIVE_TRAY_HWND.compare_exchange(0, hwnd_raw, Ordering::SeqCst, Ordering::SeqCst);
        if shared.stopping.load(Ordering::SeqCst) {
            cleanup(true);
            return;
        }
        let mut msg = WinMsg::default();
        while unsafe { GetMessageW(&mut msg, ptr::null_mut(), 0, 0) } > 0
            && msg.message != WM_APP_QUIT
        {
            unsafe {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        cleanup(true);
    }

    pub struct WindowsNativeTray {
        hwnd: usize,
        shared: Option<Arc<WinTrayShared>>,
        worker: Mutex<Option<JoinHandle<()>>>,
        status: TrayStatus,
    }

    impl WindowsNativeTray {
        pub fn attach(config: NativeTrayConfig, callback: TrayEventCallback) -> Self {
            let tooltip = if config.display_name.trim().is_empty() {
                "Regents Cloak".into()
            } else {
                config.display_name
            };
            let aumid = if config.bundle_id.trim().is_empty() {
                super::WINDOWS_APP_USER_MODEL_ID.into()
            } else {
                config.bundle_id
            };
            let shared = Arc::new(WinTrayShared {
                u_id: if config.is_dev {
                    0x434C_4B02
                } else {
                    0x434C_4B01
                },
                adapter_tooltip: tooltip,
                is_dev: config.is_dev,
                stopping: AtomicBool::new(false),
                callback,
                state: Mutex::new(config.initial_state),
                balloons: Mutex::new(VecDeque::new()),
            });
            let (tx, rx) = mpsc::sync_channel(0);
            let s_w = Arc::clone(&shared);
            let handle = std::thread::Builder::new()
                .name("cloak-win32-tray".into())
                .spawn(move || run_win32_tray_pump(s_w, tx))
                .ok();
            let (result, timed_out) =
                await_worker_ready(handle.is_some(), rx, &shared.stopping, "Win32 tray");
            match result {
                Ok(hwnd) => Self {
                    hwnd,
                    shared: Some(shared),
                    worker: Mutex::new(handle),
                    status: TrayStatus::Attached {
                        backend: TrayBackend::TrayIconNative,
                        detail: format!("Windows Shell_NotifyIconW ({aumid})"),
                    },
                },
                Err(reason) => {
                    if !timed_out && let Some(h) = handle {
                        let _ = h.join();
                    }
                    Self {
                        hwnd: 0,
                        shared: None,
                        worker: Mutex::new(None),
                        status: TrayStatus::Unavailable { reason },
                    }
                }
            }
        }

        pub fn status(&self) -> TrayStatus {
            self.status.clone()
        }

        pub fn update(&self, state: &TrayMenuState) {
            let Some(ref shared) = self.shared else {
                return;
            };
            if let Ok(mut g) = shared.state.lock() {
                if *g == *state {
                    return;
                }
                *g = state.clone();
            }
            if self.hwnd != 0 {
                unsafe { PostMessageW(self.hwnd as *mut c_void, WM_APP_UPDATE, 0, 0) };
            }
        }
    }

    impl Drop for WindowsNativeTray {
        fn drop(&mut self) {
            if let Some(ref shared) = self.shared {
                shared.stopping.store(true, Ordering::SeqCst);
            }
            if self.hwnd != 0 {
                unsafe {
                    PostMessageW(self.hwnd as *mut c_void, WM_CANCELMODE, 0, 0);
                    PostMessageW(self.hwnd as *mut c_void, WM_APP_QUIT, 0, 0);
                }
            }
            crate::join_thread(&self.worker);
        }
    }

    fn try_post_tray_balloon(title: &str, body: &str, play_sound: bool) -> bool {
        let hwnd = ACTIVE_TRAY_HWND.load(Ordering::SeqCst);
        let Some(shared) = (hwnd != 0)
            .then(|| tray_map().lock().ok().and_then(|m| m.get(&hwnd).cloned()))
            .flatten()
            .filter(|s| !s.stopping.load(Ordering::SeqCst))
        else {
            return false;
        };
        let Ok(mut q) = shared.balloons.lock() else {
            return false;
        };
        if q.len() >= 16 {
            q.pop_front();
        }
        q.push_back((title.to_owned(), body.to_owned(), play_sound));
        drop(q);
        unsafe { PostMessageW(hwnd as *mut c_void, WM_APP_BALLOON, 0, 0) != 0 }
    }

    fn escape_xml(raw: &str) -> String {
        let mut out = String::with_capacity(raw.len());
        for ch in raw.chars() {
            match ch {
                '&' => out.push_str("&amp;"),
                '<' => out.push_str("&lt;"),
                '>' => out.push_str("&gt;"),
                '"' => out.push_str("&quot;"),
                '\'' => out.push_str("&apos;"),
                c if c.is_control() => out.push(' '),
                c if !c.is_ascii() => out.push_str(&format!("&#x{:X};", c as u32)),
                c => out.push(c),
            }
        }
        out
    }

    pub(super) fn post_windows_redacted_notification(
        app_id: &str,
        title: &str,
        body: &str,
        play_sound: bool,
    ) -> Result<(), PlatformError> {
        if try_post_tray_balloon(title, body, play_sound) {
            return Ok(());
        }
        let safe_id: String = app_id
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
            .take(100)
            .collect();
        let aumid = if safe_id.is_empty() {
            super::WINDOWS_APP_USER_MODEL_ID
        } else {
            &safe_id
        };
        let (xml_title, xml_body) = (escape_xml(title), escape_xml(body));
        let audio = if play_sound {
            ""
        } else {
            "<audio silent=\"true\"/>"
        };
        let script = format!(
            "$ErrorActionPreference='Stop';\
             [Windows.UI.Notifications.ToastNotificationManager,\
             Windows.UI.Notifications,ContentType=WindowsRuntime]|Out-Null;\
             [Windows.Data.Xml.Dom.XmlDocument,\
             Windows.Data.Xml.Dom.XmlDocument,ContentType=WindowsRuntime]|Out-Null;\
             $x='<toast><visual><binding template=\"ToastGeneric\">\
             <text>{xml_title}</text><text>{xml_body}</text>\
             </binding></visual>{audio}</toast>';\
             $d=New-Object Windows.Data.Xml.Dom.XmlDocument;$d.LoadXml($x);\
             $t=[Windows.UI.Notifications.ToastNotification]::new($d);\
             [Windows.UI.Notifications.ToastNotificationManager]::\
             CreateToastNotifier('{aumid}').Show($t)"
        );
        let utf16_le: Vec<u8> = script.encode_utf16().flat_map(u16::to_le_bytes).collect();
        let encoded = crate::base64_encode(&utf16_le);
        use std::os::windows::fs::MetadataExt as _;
        use std::path::{Component, Path, Prefix};
        let is_safe_disk_path = |p: &Path| {
            let mut comps = p.components();
            matches!(comps.next(), Some(Component::Prefix(pre)) if matches!(pre.kind(), Prefix::Disk(_)))
                && matches!(comps.next(), Some(Component::RootDir))
                && !p.components().any(|c| matches!(c, Component::ParentDir))
                && std::fs::symlink_metadata(p).is_ok_and(|m| (m.file_attributes() & 0x0400) == 0)
        };
        let sys_root = std::env::var_os("SystemRoot")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .filter(|p| is_safe_disk_path(p))
            .unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
        let ps_exe = sys_root.join(r"System32\WindowsPowerShell\v1.0\powershell.exe");
        if !is_safe_disk_path(&ps_exe) {
            return Err(PlatformError::Unavailable(
                "Refusing unsafe Windows PowerShell path for toast notification.".into(),
            ));
        }
        let mut cmd = Command::new(&ps_exe);
        cmd.env_clear()
            .env("SystemRoot", &sys_root)
            .env("WINDIR", &sys_root);
        for key in ["TEMP", "TMP"] {
            if let Some(val) = std::env::var_os(key) {
                cmd.env(key, val);
            }
        }
        let mut child = cmd
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-WindowStyle",
                "Hidden",
                "-EncodedCommand",
                &encoded,
            ])
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| PlatformError::Unavailable(format!("Windows toast failed: {e}")))?;
        let status = wait_child_bounded(
            &mut child,
            Duration::from_secs(10),
            50,
            || PlatformError::Unavailable("Windows toast notification timed out.".into()),
            |e| PlatformError::Unavailable(format!("Windows toast wait failed: {e}")),
        )?;
        if status.success() {
            Ok(())
        } else {
            Err(PlatformError::Unavailable(format!(
                "Windows toast notification exited with status {:?}",
                status.code()
            )))
        }
    }
}

#[cfg(target_os = "windows")]
pub use windows_native_shell::WindowsNativeTray;

#[cfg(target_os = "windows")]
pub(crate) fn post_windows_redacted_notification(
    app_id: &str,
    title: &str,
    body: &str,
    play_sound: bool,
) -> Result<(), PlatformError> {
    windows_native_shell::post_windows_redacted_notification(app_id, title, body, play_sound)
}
