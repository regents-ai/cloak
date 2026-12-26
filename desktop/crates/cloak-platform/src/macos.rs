//! macOS platform adapters: Keychain (Data Protection + non-destructive login fallback),
//! Touch ID presence, `NSStatusItem`, Seatbelt + Virtualization.framework confinement,
//! Carbon global hotkeys, Rust automation actions and the AppleScript bridge.

use crate::{
    ConfinementAdapter, ConfinementPlan, ConfinementStatus, GlobalHotkeySpec, OwnerPresenceAuth,
    OwnerPresenceResult, PlatformAutomationAction, PlatformError, SandboxBackend, SecretVault,
    check_read_only_vault, is_valid_keychain_field, map_hotkey_modifiers, sanitize_presence_reason,
};
use serde::Serialize;
use std::path::PathBuf;

pub const MACOS_KEYCHAIN_ACCESS_GROUP: &str = "367G3Z7G3J.sh.regents.cloak";
pub const MACOS_BUNDLE_ID_PROD: &str = "sh.regents.cloak";
pub const MACOS_APPLESCRIPT_SUITE_CODE: &str = "RCLK";

#[derive(Debug, Clone, Default)]
pub struct MacOsKeychainVault {
    pub is_dev: bool,
    pub dev_label: Option<char>,
    pub use_data_protection: bool,
    pub read_only: bool,
}

enum KeychainLookup {
    Metadata,
    Password,
}

impl MacOsKeychainVault {
    pub fn service_name(&self, base: &str) -> String {
        if !self.is_dev {
            return base.to_owned();
        }
        match self.dev_label.filter(char::is_ascii_alphabetic) {
            Some(ch) => format!("{base}.dev.{}", ch.to_ascii_lowercase()),
            None => format!("{base}.dev"),
        }
    }

    pub fn should_skip_legacy_keychain(&self) -> bool {
        if !self.is_dev {
            return false;
        }
        if std::env::var("CLOAK_DEV_NO_KEYCHAIN").as_deref() == Ok("1") {
            return true;
        }
        let home = ["CFFIXED_USER_HOME", "HOME"]
            .into_iter()
            .find_map(|k| std::env::var(k).ok().filter(|s| !s.is_empty()));
        let Some(home) = home else {
            return false;
        };
        let dir = PathBuf::from(home).join("Library/Keychains");
        !dir.join("login.keychain-db").exists() && !dir.join("login.keychain").exists()
    }

    fn lookup(
        &self,
        service: &str,
        account: &str,
        lookup: KeychainLookup,
    ) -> Result<Option<Vec<u8>>, PlatformError> {
        validate_keychain_field(service, false)?;
        validate_keychain_field(account, true)?;
        #[cfg(target_os = "macos")]
        {
            if self.should_skip_legacy_keychain() {
                return Err(PlatformError::StoreLocked(
                    "macOS dev keychain skipped".into(),
                ));
            }
            let mut cmd = std::process::Command::new("/usr/bin/security");
            cmd.args(["find-generic-password", "-s", &self.service_name(service)]);
            if !account.is_empty() {
                cmd.args(["-a", account]);
            }
            // Metadata probes must omit -w to avoid prompting for secret bytes.
            let op = match lookup {
                KeychainLookup::Password => {
                    cmd.arg("-w");
                    "security lookup failed"
                }
                KeychainLookup::Metadata => "security metadata lookup",
            };
            let out = cmd
                .output()
                .map_err(|e| PlatformError::Storage(format!("{op}: {e}")))?;
            if out.status.success() {
                return Ok(Some(out.stdout));
            }
            classify_macos_keychain_error(out.status.code(), &String::from_utf8_lossy(&out.stderr))
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = lookup;
            Err(PlatformError::Unsupported("non-macOS host"))
        }
    }
}

impl SecretVault for MacOsKeychainVault {
    fn get_secret(&self, service: &str, account: &str) -> Result<Option<String>, PlatformError> {
        self.lookup(service, account, KeychainLookup::Password)?
            .map(|bytes| {
                let val = String::from_utf8(bytes)
                    .map_err(|e| PlatformError::Storage(format!("non-UTF-8 secret: {e}")))?;
                Ok(val.trim_end_matches(['\r', '\n']).to_owned())
            })
            .transpose()
    }

    fn has_secret_non_interactive(
        &self,
        service: &str,
        account: &str,
    ) -> Result<bool, PlatformError> {
        Ok(self
            .lookup(service, account, KeychainLookup::Metadata)?
            .is_some())
    }

    fn set_secret(&self, service: &str, account: &str, value: &str) -> Result<(), PlatformError> {
        check_read_only_vault(self.read_only, "write", "macOS Keychain migration")?;
        validate_keychain_field(service, false)?;
        validate_keychain_field(account, false)?;
        #[cfg(target_os = "macos")]
        {
            use std::fmt::Write as _;
            use std::io::Write as _;
            use std::process::Stdio;
            if self.should_skip_legacy_keychain() {
                return Err(PlatformError::StoreLocked(
                    "macOS dev keychain unavailable".into(),
                ));
            }
            let svc = self.service_name(service);
            let esc = |s: &str| s.replace('\\', "\\\\").replace('"', "\\\"");
            let secret_arg = if value.is_empty() {
                "-w \"\"".to_owned()
            } else {
                let mut hex_val = String::with_capacity(3 + value.len() * 2);
                hex_val.push_str("-X ");
                for b in value.as_bytes() {
                    let _ = write!(hex_val, "{b:02x}");
                }
                hex_val
            };
            let mut child = std::process::Command::new("/usr/bin/security")
                .arg("-i")
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::piped())
                .spawn()
                .map_err(|e| PlatformError::Storage(format!("security spawn: {e}")))?;
            if let Some(mut stdin) = child.stdin.take() {
                let line = format!(
                    "add-generic-password -U -s \"{}\" -a \"{}\" {secret_arg}\n",
                    esc(&svc),
                    esc(account)
                );
                stdin
                    .write_all(line.as_bytes())
                    .map_err(|e| PlatformError::Storage(format!("security stdin: {e}")))?;
            }
            let out = child
                .wait_with_output()
                .map_err(|e| PlatformError::Storage(format!("security wait: {e}")))?;
            if out.status.success() {
                Ok(())
            } else {
                Err(PlatformError::Storage(format!(
                    "macOS Keychain write failed (status {:?})",
                    out.status.code()
                )))
            }
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = value;
            Err(PlatformError::Unsupported("non-macOS host"))
        }
    }

    fn delete_secret(&self, service: &str, account: &str) -> Result<bool, PlatformError> {
        check_read_only_vault(self.read_only, "delete", "macOS Keychain migration")?;
        validate_keychain_field(service, false)?;
        validate_keychain_field(account, false)?;
        #[cfg(target_os = "macos")]
        {
            let svc = self.service_name(service);
            let out = std::process::Command::new("/usr/bin/security")
                .args(["delete-generic-password", "-s", &svc, "-a", account])
                .output()
                .map_err(|e| PlatformError::Storage(format!("security delete: {e}")))?;
            if out.status.success() {
                Ok(true)
            } else if out.status.code() == Some(44) {
                Ok(false)
            } else {
                Err(PlatformError::Storage(format!(
                    "macOS Keychain delete failed (status {:?})",
                    out.status.code()
                )))
            }
        }
        #[cfg(not(target_os = "macos"))]
        {
            Err(PlatformError::Unsupported("non-macOS host"))
        }
    }
}

fn validate_keychain_field(raw: &str, allow_empty: bool) -> Result<(), PlatformError> {
    if !is_valid_keychain_field(raw, allow_empty) {
        return Err(PlatformError::InvalidInput(
            "keychain identifier is empty or contains control characters".into(),
        ));
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn classify_macos_keychain_error(
    code: Option<i32>,
    stderr: &str,
) -> Result<Option<Vec<u8>>, PlatformError> {
    if code == Some(44) || stderr.contains("specified item could not be found") {
        return Ok(None);
    }
    Err(match code {
        Some(50 | 53) => {
            PlatformError::StoreLocked("macOS Keychain could not be opened or is missing".into())
        }
        Some(51) => PlatformError::AuthDenied("macOS Keychain authentication failed".into()),
        Some(36) => PlatformError::StoreLocked("macOS Keychain is locked or denied".into()),
        _ if stderr.contains("User interaction is not allowed") || stderr.contains("locked") => {
            PlatformError::StoreLocked("macOS Keychain is locked or denied".into())
        }
        Some(128) => PlatformError::AuthDenied("macOS Keychain authorization was cancelled".into()),
        _ if stderr.contains("User canceled") => {
            PlatformError::AuthDenied("macOS Keychain authorization was cancelled".into())
        }
        _ => PlatformError::Storage(format!("macOS Keychain read refused (status {code:?})")),
    })
}

#[derive(Debug, Clone)]
pub struct MacOsTouchIdAuth {
    pub allow_passcode_fallback: bool,
}

impl Default for MacOsTouchIdAuth {
    fn default() -> Self {
        Self {
            allow_passcode_fallback: true,
        }
    }
}

/// Maps Apple `LocalAuthentication` `LAError` codes into honest `PlatformError` variants.
pub fn classify_la_error(code: Option<isize>, detail: Option<&str>) -> PlatformError {
    use PlatformError::{AuthDenied, Unavailable};
    let fallback = |msg: &str| {
        detail
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(msg)
            .to_owned()
    };
    match code {
        Some(-2) => AuthDenied("Owner authentication was cancelled.".into()),
        Some(-4) => AuthDenied("Owner authentication was cancelled by macOS.".into()),
        Some(-9) => AuthDenied("Owner authentication was cancelled by Cloak.".into()),
        Some(-3) => AuthDenied("Owner chose fallback outside Touch ID biometrics.".into()),
        Some(-5) => Unavailable("macOS account password or passcode is not set.".into()),
        Some(-6) => Unavailable("Touch ID / biometry is not available on this Mac.".into()),
        Some(-7) => Unavailable("Touch ID / biometry is not enrolled on this Mac.".into()),
        Some(-8) => {
            Unavailable("Touch ID is locked out; unlock macOS with your password first.".into())
        }
        Some(-10) => Unavailable("LocalAuthentication context was invalidated.".into()),
        Some(-14..=-11) => Unavailable(fallback("Biometry or companion device is unavailable.")),
        Some(-1004) => Unavailable(
            "Owner authentication requires an interactive macOS desktop session.".into(),
        ),
        _ => AuthDenied(fallback("macOS device owner authentication failed.")),
    }
}

impl OwnerPresenceAuth for MacOsTouchIdAuth {
    fn verify_presence(
        &self,
        reason: &str,
        auth_generation: u64,
    ) -> Result<OwnerPresenceResult, PlatformError> {
        let prompt = sanitize_presence_reason(reason, "Touch ID")?;
        #[cfg(target_os = "macos")]
        {
            macos_la::evaluate_device_owner(&prompt, self.allow_passcode_fallback, auth_generation)
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = (prompt, auth_generation);
            Err(PlatformError::Unsupported("non-macOS host"))
        }
    }
}

#[cfg(target_os = "macos")]
use std::ffi::{c_char, c_void};

#[cfg(target_os = "macos")]
#[link(name = "objc", kind = "dylib")]
unsafe extern "C" {
    pub(crate) fn objc_getClass(name: *const c_char) -> *mut c_void;
    pub(crate) fn objc_msgSend();
    pub(crate) fn objc_release(obj: *mut c_void);
}

#[cfg(target_os = "macos")]
macro_rules! objc_method {
    ($vis:vis fn $name:ident($($arg:ident: $ty:ty),*) $(-> $ret:ty)?) => {
        $vis unsafe fn $name(obj: *mut c_void, selector: *mut c_void, $($arg: $ty),*) $(-> $ret)? {
            type Method = unsafe extern "C" fn(*mut c_void, *mut c_void, $($ty),*) $(-> $ret)?;
            let send = unsafe {
                std::mem::transmute::<unsafe extern "C" fn(), Method>(crate::macos::objc_msgSend)
            };
            unsafe { send(obj, selector, $($arg),*) }
        }
    };
}
#[cfg(target_os = "macos")]
pub(crate) use objc_method;

#[cfg(target_os = "macos")]
pub(crate) mod cf {
    use std::ffi::c_void;

    const K_CF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        pub(crate) static kCFAllocatorDefault: *const c_void;
        fn CFStringCreateWithBytes(
            alloc: *const c_void,
            bytes: *const u8,
            num_bytes: isize,
            encoding: u32,
            is_external_representation: u8,
        ) -> *const c_void;
        fn CFRelease(cf: *const c_void);
    }

    pub(crate) struct CfRef(*const c_void);

    impl CfRef {
        pub(crate) fn new(ptr: *const c_void) -> Option<Self> {
            (!ptr.is_null()).then_some(Self(ptr))
        }
        pub(crate) fn as_ptr(&self) -> *const c_void {
            self.0
        }
    }

    impl Drop for CfRef {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe { CFRelease(self.0) };
            }
        }
    }

    pub(crate) struct CfStr(CfRef);

    impl CfStr {
        pub(crate) fn new(s: &str) -> Option<Self> {
            Self::try_new(s).ok().flatten()
        }

        pub(crate) fn try_new(s: &str) -> Result<Option<Self>, std::num::TryFromIntError> {
            let len = isize::try_from(s.len())?;
            let raw = unsafe {
                CFStringCreateWithBytes(
                    kCFAllocatorDefault,
                    s.as_ptr(),
                    len,
                    K_CF_STRING_ENCODING_UTF8,
                    0,
                )
            };
            Ok(CfRef::new(raw).map(Self))
        }

        pub(crate) fn as_ptr(&self) -> *const c_void {
            self.0.as_ptr()
        }
    }
}

#[cfg(target_os = "macos")]
pub(crate) mod objc {
    pub(crate) use super::cf::CfStr;
    use std::ffi::{CStr, c_char, c_void};

    #[link(name = "objc", kind = "dylib")]
    unsafe extern "C" {
        fn sel_registerName(name: *const c_char) -> *mut c_void;
        fn objc_autoreleasePoolPush() -> *mut c_void;
        fn objc_autoreleasePoolPop(pool: *mut c_void);
    }

    pub(crate) struct PoolGuard(*mut c_void);

    impl PoolGuard {
        pub(crate) fn push() -> Self {
            Self(unsafe { objc_autoreleasePoolPush() })
        }
    }

    impl Drop for PoolGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe { objc_autoreleasePoolPop(self.0) };
            }
        }
    }

    pub(crate) fn cls(name: &CStr) -> *mut c_void {
        unsafe { super::objc_getClass(name.as_ptr()) }
    }

    pub(crate) fn sel(name: &CStr) -> *mut c_void {
        unsafe { sel_registerName(name.as_ptr()) }
    }

    objc_method!(pub(crate) fn msg_ptr() -> *mut c_void);
    objc_method!(pub(crate) fn msg_void());
    objc_method!(pub(crate) fn msg_isize() -> isize);
    objc_method!(pub(crate) fn msg_usize() -> usize);
    objc_method!(pub(crate) fn msg_i8() -> i8);
    objc_method!(pub(crate) fn msg_utf8() -> *const c_char);
    objc_method!(pub(crate) fn msg_void_ptr(arg: *const c_void));
    objc_method!(pub(crate) fn msg_void_i8(flag: i8));
    objc_method!(pub(crate) fn msg_ptr_ptr(arg: *const c_void) -> *mut c_void);
    objc_method!(pub(crate) fn msg_i8_ptr(arg: *const c_void) -> i8);

    pub(crate) unsafe fn send_ptr(obj: *mut c_void, s: &CStr) -> *mut c_void {
        unsafe { msg_ptr(obj, sel(s)) }
    }
    pub(crate) unsafe fn send_void(obj: *mut c_void, s: &CStr) {
        unsafe { msg_void(obj, sel(s)) }
    }
    pub(crate) unsafe fn send_isize(obj: *mut c_void, s: &CStr) -> isize {
        unsafe { msg_isize(obj, sel(s)) }
    }
    pub(crate) unsafe fn send_usize(obj: *mut c_void, s: &CStr) -> usize {
        unsafe { msg_usize(obj, sel(s)) }
    }
    pub(crate) unsafe fn send_bool(obj: *mut c_void, s: &CStr) -> bool {
        unsafe { msg_i8(obj, sel(s)) != 0 }
    }
    pub(crate) unsafe fn send_void_ptr(obj: *mut c_void, s: &CStr, arg: *const c_void) {
        unsafe { msg_void_ptr(obj, sel(s), arg) }
    }
    pub(crate) unsafe fn send_void_bool(obj: *mut c_void, s: &CStr, flag: bool) {
        unsafe { msg_void_i8(obj, sel(s), i8::from(flag)) }
    }
    pub(crate) unsafe fn send_ptr_ptr(
        obj: *mut c_void,
        s: &CStr,
        arg: *const c_void,
    ) -> *mut c_void {
        unsafe { msg_ptr_ptr(obj, sel(s), arg) }
    }
    pub(crate) unsafe fn responds_to(obj: *mut c_void, s: &CStr) -> bool {
        !obj.is_null() && unsafe { msg_i8_ptr(obj, sel(c"respondsToSelector:"), sel(s)) != 0 }
    }

    pub(crate) unsafe fn ns_string_to_rust(ns_str: *mut c_void) -> Option<String> {
        if ns_str.is_null() {
            return None;
        }
        let raw = unsafe { msg_utf8(ns_str, sel(c"UTF8String")) };
        if raw.is_null() {
            return None;
        }
        Some(
            unsafe { CStr::from_ptr(raw) }
                .to_string_lossy()
                .into_owned(),
        )
    }

    pub(crate) unsafe fn autoreleased_ns_string(value: &str) -> *mut c_void {
        let ns_string = cls(c"NSString");
        let Ok(c_val) = std::ffi::CString::new(value) else {
            return std::ptr::null_mut();
        };
        if ns_string.is_null() {
            return std::ptr::null_mut();
        }
        unsafe { send_ptr_ptr(ns_string, c"stringWithUTF8String:", c_val.as_ptr().cast()) }
    }

    pub(crate) unsafe fn alloc_init(cls: *mut c_void) -> *mut c_void {
        let alloc = unsafe { send_ptr(cls, c"alloc") };
        if alloc.is_null() {
            alloc
        } else {
            unsafe { send_ptr(alloc, c"init") }
        }
    }

    pub(crate) unsafe fn set_cf_str(obj: *mut c_void, selector: &CStr, value: &str) {
        if let Some(s) = CfStr::new(value) {
            unsafe { send_void_ptr(obj, selector, s.as_ptr()) };
        }
    }
}

#[cfg(target_os = "macos")]
mod macos_la {
    use super::objc::{CfStr, PoolGuard, alloc_init, cls, sel, send_isize, send_ptr, send_void};
    use super::{classify_la_error, objc_release};
    use crate::{OwnerPresenceResult, PlatformError};
    use std::ffi::{CStr, c_char, c_int, c_ulong, c_void};
    use std::ptr;
    use std::sync::{Arc, Condvar, Mutex};
    use std::time::Duration;

    const LA_POLICY_BIOMETRICS: isize = 1;
    const LA_POLICY_DEVICE_OWNER: isize = 2;
    const BLOCK_HAS_COPY_DISPOSE: c_int = 1 << 25;
    const PROMPT_TIMEOUT: Duration = Duration::from_secs(120);

    #[link(name = "LocalAuthentication", kind = "framework")]
    unsafe extern "C" {
        static LAErrorDomain: *const c_void;
    }

    unsafe extern "C" {
        static _NSConcreteStackBlock: [usize; 32];
    }

    struct OwnedLaContext(*mut c_void);

    impl OwnedLaContext {
        fn invalidate(&self) {
            if !self.0.is_null() {
                unsafe { send_void(self.0, c"invalidate") };
            }
        }
    }

    impl Drop for OwnedLaContext {
        fn drop(&mut self) {
            if !self.0.is_null() {
                self.invalidate();
                unsafe { objc_release(self.0) };
                self.0 = ptr::null_mut();
            }
        }
    }

    struct LaReply {
        success: bool,
        error_code: Option<isize>,
        error_desc: Option<String>,
    }

    struct LaReplyState {
        outcome: Mutex<Option<LaReply>>,
        condvar: Condvar,
    }

    #[repr(C)]
    struct BlockDescriptor {
        reserved: c_ulong,
        size: c_ulong,
        copy_helper: unsafe extern "C" fn(*mut c_void, *const c_void),
        dispose_helper: unsafe extern "C" fn(*mut c_void),
    }

    #[repr(C)]
    struct LaReplyBlock {
        isa: *const c_void,
        flags: c_int,
        reserved: c_int,
        invoke: unsafe extern "C" fn(*mut LaReplyBlock, i8, *mut c_void),
        descriptor: *const BlockDescriptor,
        state: *const LaReplyState,
    }

    unsafe extern "C" fn la_reply_copy(_dst: *mut c_void, src: *const c_void) {
        let state = unsafe { (*(src as *const LaReplyBlock)).state };
        if !state.is_null() {
            unsafe { Arc::increment_strong_count(state) };
        }
    }

    unsafe extern "C" fn la_reply_dispose(src: *mut c_void) {
        let state = unsafe { (*(src as *const LaReplyBlock)).state };
        if !state.is_null() {
            drop(unsafe { Arc::from_raw(state) });
        }
    }

    unsafe extern "C" fn la_reply_invoke(
        block: *mut LaReplyBlock,
        success: i8,
        error: *mut c_void,
    ) {
        let _pool = PoolGuard::push();
        if block.is_null() {
            return;
        }
        let state_ptr = unsafe { (*block).state };
        if state_ptr.is_null() {
            return;
        }
        let (error_code, error_desc) = if success == 0 && !error.is_null() {
            extract_ns_error(error)
        } else {
            (None, None)
        };
        let state = unsafe { &*state_ptr };
        if let Ok(mut guard) = state.outcome.lock() {
            *guard = Some(LaReply {
                success: success != 0,
                error_code,
                error_desc,
            });
            state.condvar.notify_one();
        }
    }

    static LA_REPLY_DESCRIPTOR: BlockDescriptor = BlockDescriptor {
        reserved: 0,
        size: std::mem::size_of::<LaReplyBlock>() as c_ulong,
        copy_helper: la_reply_copy,
        dispose_helper: la_reply_dispose,
    };

    struct StackStateArcGuard(*const LaReplyState);

    impl Drop for StackStateArcGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                drop(unsafe { Arc::from_raw(self.0) });
            }
        }
    }

    objc_method!(fn msg_utf8() -> *const c_char);
    objc_method!(fn set_reuse_duration(duration: f64));
    objc_method!(fn can_evaluate(policy: isize, error: *mut *mut c_void) -> i8);
    objc_method!(fn evaluate(policy: isize, reason: *const c_void, reply: *mut LaReplyBlock));

    fn extract_ns_error(err: *mut c_void) -> (Option<isize>, Option<String>) {
        if err.is_null() {
            return (None, None);
        }
        let code = unsafe { send_isize(err, c"code") };
        let desc = unsafe { send_ptr(err, c"localizedDescription") };
        let detail = (!desc.is_null())
            .then(|| unsafe { msg_utf8(desc, sel(c"UTF8String")) })
            .filter(|p| !p.is_null())
            .map(|t| unsafe { CStr::from_ptr(t) }.to_string_lossy().into_owned());
        (Some(code), detail)
    }

    pub(super) fn evaluate_device_owner(
        reason: &str,
        allow_passcode_fallback: bool,
        auth_generation: u64,
    ) -> Result<OwnerPresenceResult, PlatformError> {
        let _pool = PoolGuard::push();
        // Force LocalAuthentication.framework symbol reference so ld64 records LC_LOAD_DYLIB.
        if unsafe { LAErrorDomain }.is_null() {
            return Err(PlatformError::Unavailable(
                "LocalAuthentication.framework is unavailable on this Mac.".into(),
            ));
        }
        let c = cls(c"LAContext");
        let ctx_ptr = if c.is_null() {
            ptr::null_mut()
        } else {
            unsafe { alloc_init(c) }
        };
        if ctx_ptr.is_null() {
            return Err(PlatformError::Unavailable(
                "LocalAuthentication LAContext is unavailable.".into(),
            ));
        }
        let ctx = OwnedLaContext(ctx_ptr);
        // Always require fresh presence (zero silent reuse window).
        unsafe {
            set_reuse_duration(
                ctx.0,
                sel(c"setTouchIDAuthenticationAllowableReuseDuration:"),
                0.0,
            );
        }
        let policy = if allow_passcode_fallback {
            LA_POLICY_DEVICE_OWNER
        } else {
            LA_POLICY_BIOMETRICS
        };
        let mut can_err = ptr::null_mut();
        if unsafe {
            can_evaluate(
                ctx.0,
                sel(c"canEvaluatePolicy:error:"),
                policy,
                &mut can_err,
            )
        } == 0
        {
            let (code, desc) = extract_ns_error(can_err);
            return Err(classify_la_error(code, desc.as_deref()));
        }
        let mechanism = if unsafe { send_isize(ctx.0, c"biometryType") } != 0 {
            "touch_id"
        } else {
            "passcode_fallback"
        };
        let cf_reason = CfStr::try_new(reason)
            .map_err(|_| PlatformError::InvalidInput("Touch ID reason too long".into()))?
            .ok_or_else(|| {
                PlatformError::Unavailable(
                    "failed to allocate NSString for LocalAuthentication prompt".into(),
                )
            })?;
        let shared = Arc::new(LaReplyState {
            outcome: Mutex::new(None),
            condvar: Condvar::new(),
        });
        let raw_state = Arc::into_raw(Arc::clone(&shared));
        let _stack_arc_guard = StackStateArcGuard(raw_state);
        let mut block = LaReplyBlock {
            isa: (&raw const _NSConcreteStackBlock).cast::<c_void>(),
            flags: BLOCK_HAS_COPY_DISPOSE,
            reserved: 0,
            invoke: la_reply_invoke,
            descriptor: &raw const LA_REPLY_DESCRIPTOR,
            state: raw_state,
        };
        unsafe {
            evaluate(
                ctx.0,
                sel(c"evaluatePolicy:localizedReason:reply:"),
                policy,
                cf_reason.as_ptr(),
                &mut block,
            );
        }
        let guard = shared
            .outcome
            .lock()
            .map_err(|_| PlatformError::Unavailable("LocalAuthentication state poisoned".into()))?;
        let (mut guard, _) = shared
            .condvar
            .wait_timeout_while(guard, PROMPT_TIMEOUT, |slot| slot.is_none())
            .map_err(|_| PlatformError::Unavailable("LocalAuthentication wait poisoned".into()))?;
        let Some(reply) = guard.take() else {
            ctx.invalidate();
            return Err(PlatformError::AuthDenied(
                "macOS owner authentication prompt timed out.".into(),
            ));
        };
        if reply.success {
            Ok(OwnerPresenceResult {
                auth_generation,
                verified: true,
                mechanism: mechanism.into(),
            })
        } else {
            Err(classify_la_error(
                reply.error_code,
                reply.error_desc.as_deref(),
            ))
        }
    }
}

crate::impl_owned_clipboard_guard!(MacOsClipboardGuard);

#[derive(Debug, Default, Clone)]
pub struct MacOsConfinementAdapter;

fn validate_seatbelt_path(path: &str) -> Result<&str, PlatformError> {
    if path.is_empty()
        || !path.starts_with('/')
        || path
            .chars()
            .any(|c| c.is_control() || matches!(c, '"' | '\\' | '(' | ')' | ';'))
        || path.split('/').any(|seg| seg == "..")
    {
        return Err(PlatformError::InvalidInput(
            "invalid or unsafe path in Seatbelt confinement plan".into(),
        ));
    }
    Ok(path)
}

impl MacOsConfinementAdapter {
    pub fn build_seatbelt_profile(plan: &ConfinementPlan) -> Result<String, PlatformError> {
        if plan.worker_name.trim().is_empty() {
            return Err(PlatformError::InvalidInput("worker name required".into()));
        }
        let mut lines = vec![
            "(version 1)".to_owned(),
            "(deny default)".to_owned(),
            "(allow process-exec)".to_owned(),
        ];
        for (paths, rule) in [
            (&plan.read_only_paths, "file-read*"),
            (&plan.scratch_rw_paths, "file-read* file-write*"),
        ] {
            for p in paths {
                let safe = validate_seatbelt_path(p)?;
                lines.push(format!("(allow {rule} (subpath \"{safe}\"))"));
            }
        }
        if plan.allow_loopback_only && !plan.unshare_network {
            lines.push("(allow network* (local ip \"localhost:*\"))".to_owned());
        }
        Ok(lines.join("\n"))
    }
}

impl ConfinementAdapter for MacOsConfinementAdapter {
    fn probe_status(&self) -> ConfinementStatus {
        let is_mac = cfg!(target_os = "macos");
        ConfinementStatus {
            backend: SandboxBackend::MacOsSeatbeltAndVirtualization,
            available: is_mac,
            enforces_child_death_signal: is_mac,
            network_isolation_supported: is_mac,
            vm_hypervisor_label: if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
                "Virtualization.framework (arm64 Linux guest)"
            } else {
                "Virtualization.framework (Apple Silicon required)"
            }
            .into(),
            summary: if is_mac {
                "Seatbelt worker confinement + Virtualization.framework guest ready."
            } else {
                "macOS confinement inactive on this host OS."
            }
            .into(),
        }
    }

    fn validate_plan(&self, plan: &ConfinementPlan) -> Result<(), PlatformError> {
        Self::build_seatbelt_profile(plan).map(|_| ())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MacOsAppleScriptSpec {
    pub command_name: &'static str,
    pub four_char_code: &'static str,
    pub cocoa_class: &'static str,
}

macro_rules! as_cmd {
    ($cmd:expr, $code:expr, $cls:expr) => {
        MacOsAppleScriptSpec {
            command_name: $cmd,
            four_char_code: concat!("RCLK", $code),
            cocoa_class: concat!("Cloak", $cls, "Command"),
        }
    };
}

/// Exact 7 control-only AppleScript commands from `app/RegentsCloak.sdef` (`Cloak Suite` / `RCLK`).
pub const MACOS_APPLESCRIPT_COMMANDS: &[MacOsAppleScriptSpec] = &[
    as_cmd!("start", "strt", "Start"),
    as_cmd!("pause", "paus", "Pause"),
    as_cmd!("show chat", "shch", "ShowChat"),
    as_cmd!("show agents", "shag", "ShowAgents"),
    as_cmd!("show darkbloom", "shdb", "ShowDarkbloom"),
    as_cmd!("show details", "shdt", "ShowDetails"),
    as_cmd!("show settings", "shst", "ShowSettings"),
];

pub struct MacOsAutomationBridge;

impl MacOsAutomationBridge {
    /// Retain the action names for Rust callers. This does not register system Shortcuts.
    pub fn map_intent(
        struct_name: &str,
        arg: Option<&str>,
    ) -> Result<PlatformAutomationAction, PlatformError> {
        use PlatformAutomationAction::*;
        Ok(match struct_name {
            "StartCloakIntent" => StartCloak,
            "PauseCloakIntent" => PauseCloak,
            "ToggleCoverTrafficIntent" => ToggleCoverTraffic,
            "NewPrivateChatIntent" => OpenNewChat {
                mode_hint: arg.map(ToOwned::to_owned),
            },
            "OpenCloakFundsIntent" => OpenFunds,
            "TakeCloakTourIntent" => OpenWelcomeTour,
            "OpenCloakSettingsIntent" => OpenSettings,
            "GetCloakStatusIntent" => QueryStatus,
            "IsCloakRunningIntent" => QueryIsRunning,
            "SwitchSecurityProfileIntent" => {
                let wire = match arg.unwrap_or("") {
                    "localOnly" => "localOnly",
                    "anonCloud" | "anonPrivateCloud" => "anonCloud",
                    "privateCloud" => "privateCloud",
                    other => {
                        return Err(PlatformError::InvalidInput(format!(
                            "unknown security profile '{other}'"
                        )));
                    }
                };
                SwitchSecurityProfile {
                    profile_wire: wire.into(),
                }
            }
            "ScrubSecretsIntent" => ScrubText {
                text: arg
                    .ok_or_else(|| PlatformError::InvalidInput("Provide text to scrub.".into()))?
                    .to_owned(),
            },
            "OpenQuickBarIntent" => OpenQuickBar,
            "UnloadLocalModelsIntent" => UnloadLocalModels,
            "OpenVoiceNotesIntent" => OpenVoiceNotes,
            other => {
                return Err(PlatformError::InvalidInput(format!(
                    "unregistered macOS App Intent '{other}'"
                )));
            }
        })
    }

    pub fn map_applescript(command: &str) -> Result<PlatformAutomationAction, PlatformError> {
        use PlatformAutomationAction::*;
        Ok(match command.trim().to_ascii_lowercase().as_str() {
            "start" => StartCloak,
            "pause" => PauseCloak,
            "show chat" => ShowChat,
            "show agents" => ShowAgents,
            "show darkbloom" => ShowDarkbloom,
            "show details" => ShowDetails,
            "show settings" => OpenSettings,
            other => {
                return Err(PlatformError::InvalidInput(format!(
                    "unregistered AppleScript verb '{other}'"
                )));
            }
        })
    }
}

#[cfg(target_os = "macos")]
mod scripting;

#[cfg(target_os = "macos")]
pub mod automation {
    use super::scripting::ScriptReply;
    use super::{MACOS_APPLESCRIPT_COMMANDS, MacOsAutomationBridge, PlatformAutomationAction};
    use std::collections::VecDeque;
    use std::ffi::{CStr, CString, c_char, c_void};
    use std::sync::{LazyLock, Mutex, MutexGuard, PoisonError};
    use std::task::{Poll, Waker};
    use std::time::{Duration, Instant};

    pub enum Reply {
        Done,
        Bool(bool),
        Text(String),
        Refused(&'static str),
    }

    type ReplyFn = extern "C" fn(*mut c_void, u64, i32, *const c_char);

    enum Callback {
        Foreign {
            send: ReplyFn,
            context: usize,
            id: u64,
        },
        Script(ScriptReply),
    }

    impl Callback {
        fn reply(self, result: Reply) {
            match self {
                Self::Foreign { send, context, id } => {
                    let (status, payload) = match result {
                        Reply::Done => (0, String::new()),
                        Reply::Bool(value) => (1, value.to_string()),
                        Reply::Text(text) => (2, text),
                        Reply::Refused(reason) => (3, reason.to_owned()),
                    };
                    let ctx = context as *mut c_void;
                    match CString::new(payload) {
                        Ok(text) => send(ctx, id, status, text.as_ptr()),
                        Err(_) => send(ctx, id, 3, c"Invalid reply text.".as_ptr()),
                    }
                }
                Self::Script(reply) => reply.complete(result),
            }
        }
    }

    enum EnqueueError {
        Closed(&'static str),
        Rejected(&'static str),
    }

    struct Request {
        ticket: u64,
        expires: Instant,
        action: Option<PlatformAutomationAction>,
        callback: Callback,
    }

    #[derive(Default)]
    struct Queue {
        pending: VecDeque<Request>,
        consumer: Option<Waker>,
        next_ticket: u64,
        timing: bool,
        closed: bool,
    }

    static QUEUE: LazyLock<Mutex<Queue>> = LazyLock::new(Mutex::default);
    const TIMEOUT: &str = "Cloak took too long to respond. Try again.";

    fn lock_queue() -> MutexGuard<'static, Queue> {
        QUEUE.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn expire_requests() {
        loop {
            let mut queue = lock_queue();
            let Some(first) = queue.pending.front() else {
                queue.timing = false;
                return;
            };
            let remaining = first.expires.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                let Some(request) = queue.pending.pop_front() else {
                    continue;
                };
                let consumer = (!queue.pending.is_empty())
                    .then(|| queue.consumer.take())
                    .flatten();
                drop(queue);
                request.callback.reply(Reply::Refused(TIMEOUT));
                if let Some(waker) = consumer {
                    waker.wake();
                }
            } else {
                drop(queue);
                std::thread::sleep(remaining);
            }
        }
    }

    fn try_enqueue(
        action: PlatformAutomationAction,
        callback: Callback,
    ) -> Result<(), (Callback, EnqueueError)> {
        let mut queue = lock_queue();
        if queue.closed {
            drop(queue);
            return Err((
                callback,
                EnqueueError::Closed("Cloak is unavailable. Try again."),
            ));
        }
        if queue.pending.len() >= 32 {
            drop(queue);
            return Err((
                callback,
                EnqueueError::Rejected("Cloak is unavailable. Try again."),
            ));
        }
        if !queue.timing {
            if std::thread::Builder::new().spawn(expire_requests).is_err() {
                drop(queue);
                return Err((
                    callback,
                    EnqueueError::Rejected("Cloak could not start this action."),
                ));
            }
            queue.timing = true;
        }
        queue.next_ticket += 1;
        let ticket = queue.next_ticket;
        queue.pending.push_back(Request {
            ticket,
            expires: Instant::now() + Duration::from_secs(10),
            action: Some(action),
            callback,
        });
        let consumer = queue.consumer.take();
        drop(queue);
        if let Some(waker) = consumer {
            waker.wake();
        }
        Ok(())
    }

    /// Registers the 7 `NSScriptCommand` subclasses declared in `app/RegentsCloak.sdef`
    /// on the main thread. Call on the main thread before `NSApplication` processes its
    /// first Apple event.
    pub fn register_applescript_commands() -> bool {
        super::scripting::register_applescript_commands()
    }

    pub(super) fn can_accept_request() -> bool {
        let queue = lock_queue();
        !queue.closed && queue.pending.len() < 32
    }

    pub(super) fn enqueue_applescript(action: PlatformAutomationAction, reply: ScriptReply) {
        if let Err((callback, err)) = try_enqueue(action, Callback::Script(reply)) {
            match (callback, err) {
                (Callback::Script(reply), EnqueueError::Closed(reason)) => {
                    reply.complete(Reply::Refused(reason));
                }
                (Callback::Script(reply), EnqueueError::Rejected(reason)) => {
                    reply.complete_async_on_main(Reply::Refused(reason));
                }
                (callback, EnqueueError::Closed(reason) | EnqueueError::Rejected(reason)) => {
                    callback.reply(Reply::Refused(reason));
                }
            }
        }
    }

    /// # Safety
    /// Caller lends NUL-terminated UTF-8 for this call and transfers one retained reply
    /// context. The callback must copy its payload before returning, on any thread.
    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn cloak_automation_dispatch(
        source: i32,
        name: *const c_char,
        opt_arg: *const c_char,
        req_id: u64,
        reply_fn: ReplyFn,
        reply_ctx: *mut c_void,
    ) {
        let callback = Callback::Foreign {
            send: reply_fn,
            context: reply_ctx as usize,
            id: req_id,
        };
        let cstr = |ptr: *const c_char| {
            (!ptr.is_null())
                .then(|| unsafe { CStr::from_ptr(ptr) }.to_str())
                .transpose()
        };
        let action = match (source, cstr(name), cstr(opt_arg)) {
            (0, Ok(Some(name)), Ok(arg)) => MacOsAutomationBridge::map_intent(name, arg),
            (1, Ok(Some(name)), Ok(None)) => {
                let verb = MACOS_APPLESCRIPT_COMMANDS
                    .iter()
                    .find(|s| s.cocoa_class == name)
                    .map_or(name, |s| s.command_name);
                MacOsAutomationBridge::map_applescript(verb)
            }
            _ => return callback.reply(Reply::Refused("Invalid Cloak action.")),
        };
        let Ok(action) = action else {
            return callback.reply(Reply::Refused("Check the action and its input."));
        };
        if let Err((callback, EnqueueError::Closed(reason) | EnqueueError::Rejected(reason))) =
            try_enqueue(action, callback)
        {
            callback.reply(Reply::Refused(reason));
        }
    }

    pub async fn next() -> Option<(u64, PlatformAutomationAction)> {
        std::future::poll_fn(|cx| {
            let mut queue = lock_queue();
            if queue.closed {
                return Poll::Ready(None);
            }
            if let Some(first) = queue.pending.front_mut()
                && let Some(action) = first.action.take()
            {
                return Poll::Ready(Some((first.ticket, action)));
            }
            queue.consumer = Some(cx.waker().clone());
            Poll::Pending
        })
        .await
    }

    pub fn pending(ticket: u64) -> bool {
        lock_queue()
            .pending
            .front()
            .is_some_and(|r| r.ticket == ticket && r.expires > Instant::now())
    }

    pub fn finish(ticket: u64, result: Reply) {
        let mut queue = lock_queue();
        let request = queue.pending.pop_front_if(|r| r.ticket == ticket);
        let consumer = (request.is_some() && !queue.pending.is_empty())
            .then(|| queue.consumer.take())
            .flatten();
        drop(queue);
        if let Some(request) = request {
            let reply = if request.expires <= Instant::now() {
                Reply::Refused(TIMEOUT)
            } else {
                result
            };
            request.callback.reply(reply);
        }
        if let Some(waker) = consumer {
            waker.wake();
        }
    }

    pub fn shutdown() {
        let mut queue = lock_queue();
        queue.closed = true;
        let pending = std::mem::take(&mut queue.pending);
        let consumer = queue.consumer.take();
        drop(queue);
        for request in pending {
            request.callback.reply(Reply::Refused("Cloak is quitting."));
        }
        if let Some(waker) = consumer {
            waker.wake();
        }
    }
}

/// Converts a validated `GlobalHotkeySpec` into macOS Carbon `(virtual_key_code, modifiers)`.
pub fn macos_carbon_key_for_spec(spec: &GlobalHotkeySpec) -> Result<(u32, u32), PlatformError> {
    const LETTERS: [u8; 26] = [
        0, 11, 8, 2, 14, 3, 5, 4, 34, 38, 40, 37, 46, 45, 31, 35, 12, 15, 1, 17, 32, 9, 13, 7, 16,
        6,
    ];
    const DIGITS: [u8; 10] = [29, 18, 19, 20, 21, 23, 22, 26, 28, 25];
    const FKEYS: [u8; 20] = [
        122, 120, 99, 118, 96, 97, 98, 100, 101, 109, 103, 111, 105, 107, 113, 106, 64, 79, 80, 90,
    ];
    let (key, mods) = map_hotkey_modifiers(spec, [1 << 8, 1 << 9, 1 << 11, 1 << 12], "macOS")?;
    let code = match key.as_bytes() {
        [b @ b'a'..=b'z'] => Some(u32::from(LETTERS[(b - b'a') as usize])),
        [b @ b'0'..=b'9'] => Some(u32::from(DIGITS[(b - b'0') as usize])),
        _ => key
            .strip_prefix('f')
            .and_then(|n| n.parse::<usize>().ok())
            .and_then(|n| n.checked_sub(1).and_then(|i| FKEYS.get(i)))
            .map(|&c| u32::from(c))
            .or_else(|| {
                Some(match key.as_str() {
                    "=" => 24,
                    "-" => 27,
                    "]" => 30,
                    "[" => 33,
                    "enter" => 36,
                    "'" => 39,
                    ";" => 41,
                    "\\" => 42,
                    "," => 43,
                    "/" => 44,
                    "." => 47,
                    "tab" => 48,
                    "space" => 49,
                    "`" => 50,
                    "backspace" => 51,
                    "escape" => 53,
                    "delete" => 117,
                    "left" => 123,
                    "right" => 124,
                    "down" => 125,
                    "up" => 126,
                    _ => return None,
                })
            }),
    };
    let key_code = code.ok_or_else(|| {
        PlatformError::InvalidInput(format!(
            "key '{key}' cannot be bound as a macOS global hotkey"
        ))
    })?;
    Ok((key_code, mods))
}

#[cfg(target_os = "macos")]
mod macos_carbon_hotkeys {
    use super::macos_carbon_key_for_spec;
    use crate::{
        GlobalHotkeyBackendStatus, GlobalHotkeyEvent, GlobalHotkeyRegistry, GlobalHotkeyScope,
        GlobalHotkeySpec, HotkeyEventCallback, PlatformError, check_hotkey_conflict, lock_storage,
    };
    use std::collections::BTreeMap;
    use std::ffi::c_void;
    use std::ptr;
    use std::sync::{Arc, Mutex};

    const NO_ERR: i32 = 0;
    const EVENT_NOT_HANDLED_ERR: i32 = -9874;
    const EVENT_HOTKEY_EXISTS_ERR: i32 = -9878;
    const EVENT_HOTKEY_INVALID_ERR: i32 = -9879;
    const K_EVENT_CLASS_KEYBOARD: u32 = u32::from_be_bytes(*b"keyb");
    const K_EVENT_HOT_KEY_PRESSED: u32 = 5;
    const K_EVENT_PARAM_DIRECT_OBJECT: u32 = u32::from_be_bytes(*b"----");
    const TYPE_EVENT_HOT_KEY_ID: u32 = u32::from_be_bytes(*b"hkid");
    const K_EVENT_HOT_KEY_EXCLUSIVE: u32 = 1;
    const CLOAK_HOTKEY_SIGNATURE: u32 = u32::from_be_bytes(*b"CLKH");

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct EventTypeSpec {
        event_class: u32,
        event_kind: u32,
    }

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct EventHotKeyID {
        signature: u32,
        id: u32,
    }

    #[link(name = "Carbon", kind = "framework")]
    unsafe extern "C" {
        fn GetApplicationEventTarget() -> *mut c_void;
        fn InstallEventHandler(
            target: *mut c_void,
            handler: unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void) -> i32,
            num_types: usize,
            list: *const EventTypeSpec,
            user_data: *mut c_void,
            out_ref: *mut *mut c_void,
        ) -> i32;
        fn RemoveEventHandler(handler_ref: *mut c_void) -> i32;
        fn RegisterEventHotKey(
            hot_key_code: u32,
            hot_key_modifiers: u32,
            hot_key_id: EventHotKeyID,
            target: *mut c_void,
            options: u32,
            out_ref: *mut *mut c_void,
        ) -> i32;
        fn UnregisterEventHotKey(hot_key_ref: *mut c_void) -> i32;
        fn GetEventParameter(
            event: *mut c_void,
            name: u32,
            desired_type: u32,
            out_actual_type: *mut u32,
            buffer_size: usize,
            out_actual_size: *mut usize,
            out_data: *mut c_void,
        ) -> i32;
        fn GetEventKind(event: *mut c_void) -> u32;
    }

    struct RawCarbonPtr(*mut c_void);
    unsafe impl Send for RawCarbonPtr {}

    struct RegisteredCarbonHotkey {
        id: u32,
        key_code: u32,
        mods: u32,
        handle: RawCarbonPtr,
        spec: GlobalHotkeySpec,
    }

    impl Drop for RegisteredCarbonHotkey {
        fn drop(&mut self) {
            if !self.handle.0.is_null() {
                unsafe { UnregisterEventHotKey(self.handle.0) };
            }
        }
    }

    struct DispatchState {
        callback: HotkeyEventCallback,
        id_to_action: Mutex<BTreeMap<u32, String>>,
    }

    struct CarbonInner {
        next_id: u32,
        handler_ref: Option<RawCarbonPtr>,
        handler_user_data: Option<*const DispatchState>,
        install_error: Option<i32>,
        bindings: BTreeMap<String, RegisteredCarbonHotkey>,
    }

    unsafe impl Send for CarbonInner {}

    unsafe extern "C" fn carbon_hotkey_handler(
        _next: *mut c_void,
        event: *mut c_void,
        user_data: *mut c_void,
    ) -> i32 {
        if event.is_null()
            || user_data.is_null()
            || unsafe { GetEventKind(event) } != K_EVENT_HOT_KEY_PRESSED
        {
            return EVENT_NOT_HANDLED_ERR;
        }
        let mut hk = EventHotKeyID::default();
        let status = unsafe {
            GetEventParameter(
                event,
                K_EVENT_PARAM_DIRECT_OBJECT,
                TYPE_EVENT_HOT_KEY_ID,
                ptr::null_mut(),
                std::mem::size_of::<EventHotKeyID>(),
                ptr::null_mut(),
                ptr::from_mut(&mut hk).cast::<c_void>(),
            )
        };
        if status != NO_ERR || hk.signature != CLOAK_HOTKEY_SIGNATURE {
            return EVENT_NOT_HANDLED_ERR;
        }
        let state = unsafe { &*(user_data as *const DispatchState) };
        let action = state
            .id_to_action
            .lock()
            .ok()
            .and_then(|map| map.get(&hk.id).cloned());
        if let Some(action_id) = action {
            (state.callback)(GlobalHotkeyEvent { action_id });
            NO_ERR
        } else {
            EVENT_NOT_HANDLED_ERR
        }
    }

    pub struct MacOsCarbonHotkeyBackend {
        dispatch: Arc<DispatchState>,
        inner: Mutex<CarbonInner>,
    }

    impl MacOsCarbonHotkeyBackend {
        pub fn new(callback: HotkeyEventCallback) -> Self {
            let dispatch = Arc::new(DispatchState {
                callback,
                id_to_action: Mutex::new(BTreeMap::new()),
            });
            let target = unsafe { GetApplicationEventTarget() };
            let spec = EventTypeSpec {
                event_class: K_EVENT_CLASS_KEYBOARD,
                event_kind: K_EVENT_HOT_KEY_PRESSED,
            };
            let raw_state = Arc::into_raw(Arc::clone(&dispatch));
            let mut handler_ref = ptr::null_mut();
            let status = if target.is_null() {
                EVENT_NOT_HANDLED_ERR
            } else {
                unsafe {
                    InstallEventHandler(
                        target,
                        carbon_hotkey_handler,
                        1,
                        &spec,
                        raw_state.cast_mut().cast(),
                        &mut handler_ref,
                    )
                }
            };
            let (installed_ref, retained_data, install_error) =
                if status == NO_ERR && !handler_ref.is_null() {
                    (Some(RawCarbonPtr(handler_ref)), Some(raw_state), None)
                } else {
                    drop(unsafe { Arc::from_raw(raw_state) });
                    (None, None, Some(status))
                };
            Self {
                dispatch,
                inner: Mutex::new(CarbonInner {
                    next_id: 1,
                    handler_ref: installed_ref,
                    handler_user_data: retained_data,
                    install_error,
                    bindings: BTreeMap::new(),
                }),
            }
        }

        pub fn status(&self) -> GlobalHotkeyBackendStatus {
            if let Some(code) = self.inner.lock().ok().and_then(|g| g.install_error) {
                crate::hotkey_status(
                    GlobalHotkeyScope::InAppOnly,
                    "macOS Carbon HIToolbox",
                    "In-app only (Carbon handler unavailable)",
                    format!(
                        "macOS Carbon hotkey event handler could not be installed (status {code}); \
                         shortcuts work inside Cloak windows only."
                    ),
                )
            } else {
                crate::hotkey_status(
                    GlobalHotkeyScope::Global,
                    "macOS Carbon RegisterEventHotKey",
                    "Global (macOS Carbon)",
                    "Active across all apps via Carbon RegisterEventHotKey.",
                )
            }
        }
    }

    impl GlobalHotkeyRegistry for MacOsCarbonHotkeyBackend {
        fn register(&self, mut spec: GlobalHotkeySpec) -> Result<(), PlatformError> {
            spec.modifiers = spec.normalized_modifiers();
            let (key_code, mods) = macos_carbon_key_for_spec(&spec)?;
            let mut g = lock_storage(&self.inner, "macOS hotkey lock poisoned")?;
            if let Some(code) = g.install_error {
                return Err(PlatformError::Unavailable(format!(
                    "macOS Carbon global hotkey handler unavailable (status {code})"
                )));
            }
            check_hotkey_conflict(g.bindings.iter().map(|(id, b)| (id, &b.spec)), &spec)?;
            if let Some(cur) = g.bindings.get_mut(&spec.action_id)
                && cur.key_code == key_code
                && cur.mods == mods
            {
                cur.spec = spec;
                return Ok(());
            }
            let target = unsafe { GetApplicationEventTarget() };
            if target.is_null() {
                return Err(PlatformError::Unavailable(
                    "macOS Carbon application event target unavailable".into(),
                ));
            }
            let fresh_id = g.next_id;
            g.next_id = g.next_id.wrapping_add(1).max(1);
            let mut new_ref = ptr::null_mut();
            let status = unsafe {
                RegisterEventHotKey(
                    key_code,
                    mods,
                    EventHotKeyID {
                        signature: CLOAK_HOTKEY_SIGNATURE,
                        id: fresh_id,
                    },
                    target,
                    K_EVENT_HOT_KEY_EXCLUSIVE,
                    &mut new_ref,
                )
            };
            if status != NO_ERR || new_ref.is_null() {
                let msg = match status {
                    EVENT_HOTKEY_EXISTS_ERR => format!(
                        "Shortcut '{}' is already registered by macOS or another app (status {status}).",
                        spec.display_keys
                    ),
                    EVENT_HOTKEY_INVALID_ERR => format!(
                        "Shortcut '{}' is not a valid macOS global hotkey (status {status}).",
                        spec.display_keys
                    ),
                    other => format!(
                        "macOS refused global shortcut '{}' (Carbon status {other}).",
                        spec.display_keys
                    ),
                };
                return Err(PlatformError::InvalidInput(msg));
            }
            let old = g.bindings.insert(
                spec.action_id.clone(),
                RegisteredCarbonHotkey {
                    id: fresh_id,
                    key_code,
                    mods,
                    handle: RawCarbonPtr(new_ref),
                    spec: spec.clone(),
                },
            );
            if let Ok(mut map) = self.dispatch.id_to_action.lock() {
                if let Some(ref prev) = old {
                    map.remove(&prev.id);
                }
                map.insert(fresh_id, spec.action_id);
            }
            Ok(())
        }

        fn unregister(&self, action_id: &str) -> Result<bool, PlatformError> {
            let mut g = lock_storage(&self.inner, "macOS hotkey lock poisoned")?;
            let Some(prev) = g.bindings.remove(action_id) else {
                return Ok(false);
            };
            if let Ok(mut map) = self.dispatch.id_to_action.lock() {
                map.remove(&prev.id);
            }
            Ok(true)
        }

        fn active_hotkeys(&self) -> Vec<GlobalHotkeySpec> {
            self.inner
                .lock()
                .map(|g| g.bindings.values().map(|b| b.spec.clone()).collect())
                .unwrap_or_default()
        }
    }

    impl Drop for MacOsCarbonHotkeyBackend {
        fn drop(&mut self) {
            if let Ok(mut g) = self.inner.lock() {
                g.bindings.clear();
                if let Ok(mut map) = self.dispatch.id_to_action.lock() {
                    map.clear();
                }
                if let Some(href) = g.handler_ref.take()
                    && !href.0.is_null()
                {
                    unsafe { RemoveEventHandler(href.0) };
                }
                if let Some(raw_state) = g.handler_user_data.take() {
                    drop(unsafe { Arc::from_raw(raw_state) });
                }
            }
        }
    }
}

#[cfg(target_os = "macos")]
pub use macos_carbon_hotkeys::MacOsCarbonHotkeyBackend;

#[cfg(target_os = "macos")]
mod macos_native_shell {
    use super::objc::{
        CfStr, PoolGuard, alloc_init, cls, msg_ptr, msg_void_i8, msg_void_ptr, sel, send_isize,
        send_ptr, send_void, send_void_bool, send_void_ptr, set_cf_str,
    };
    use super::objc_release;
    use crate::{
        NativeTrayConfig, PlatformError, TrayAction, TrayBackend, TrayEventCallback, TrayMenuState,
        TrayStatus, build_native_tray_menu, draw_regents_crown, format_tray_door_status,
    };
    use std::collections::BTreeMap;
    use std::ffi::{CStr, c_char, c_int, c_ulong, c_void};
    use std::process::{Command, Stdio};
    use std::ptr;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Mutex, OnceLock};

    const NS_VARIABLE_STATUS_ITEM_LENGTH: f64 = -1.0;
    const NS_NO_IMAGE: isize = 0;
    const NS_IMAGE_ONLY: isize = 1;
    const NS_IMAGE_LEADING: isize = 7;
    const RTLD_LAZY: c_int = 1;
    const UN_AUTH_OPTION_SOUND: usize = 1 << 1;
    const UN_AUTH_OPTION_ALERT: usize = 1 << 2;
    const BLOCK_IS_GLOBAL: c_int = 1 << 28;
    const BLOCK_HAS_SIGNATURE: c_int = 1 << 30;

    #[link(name = "AppKit", kind = "framework")]
    unsafe extern "C" {
        static NSApp: *mut c_void;
        static NSDeviceRGBColorSpace: *const c_void;
    }

    #[link(name = "objc", kind = "dylib")]
    unsafe extern "C" {
        fn objc_lookUpClass(name: *const c_char) -> *mut c_void;
        fn objc_allocateClassPair(
            superclass: *mut c_void,
            name: *const c_char,
            extra_bytes: usize,
        ) -> *mut c_void;
        fn objc_registerClassPair(cls: *mut c_void);
        fn objc_disposeClassPair(cls: *mut c_void);
        fn class_addMethod(
            cls: *mut c_void,
            name: *mut c_void,
            imp: *const c_void,
            types: *const c_char,
        ) -> i8;
        fn objc_retain(obj: *mut c_void) -> *mut c_void;
    }

    unsafe extern "C" {
        fn dlopen(filename: *const c_char, flags: c_int) -> *mut c_void;
        fn dispatch_async_f(
            queue: *const c_void,
            context: *mut c_void,
            work: unsafe extern "C" fn(*mut c_void),
        );
        static _dispatch_main_q: [usize; 16];
        static _NSConcreteGlobalBlock: [usize; 32];
    }

    objc_method!(fn msg_void_isize(val: isize));
    objc_method!(fn msg_ptr_isize(val: isize) -> *mut c_void);
    objc_method!(fn msg_ptr_f64(val: f64) -> *mut c_void);
    objc_method!(fn msg_ptr_2(a: *const c_void, b: *const c_void) -> *mut c_void);
    objc_method!(fn msg_ptr_3(a: *const c_void, b: *const c_void, c: *const c_void) -> *mut c_void);
    objc_method!(fn has_suffix(suffix: *const c_void) -> i8);
    objc_method!(fn is_main() -> i8);

    unsafe fn msg_void_bool(obj: *mut c_void, s: *mut c_void, flag: bool) {
        unsafe { msg_void_i8(obj, s, i8::from(flag)) }
    }

    fn load_framework(slot: &OnceLock<bool>, path: &CStr) -> bool {
        *slot.get_or_init(|| !unsafe { dlopen(path.as_ptr(), RTLD_LAZY) }.is_null())
    }

    unsafe fn regents_crown_image(image_class: *mut c_void, running: bool) -> *mut c_void {
        #[repr(C)]
        struct NSSize(f64, f64);
        // Center 44 × 26 pixels of artwork in an 18-point-high Retina image.
        const WIDTH: usize = 46;
        const HEIGHT: usize = 36;
        const SIZE: NSSize = NSSize(WIDTH as f64 / 2.0, HEIGHT as f64 / 2.0);
        type Bitmap = [[[u8; 4]; WIDTH]; HEIGHT];

        #[cfg(target_arch = "aarch64")]
        type ObjcBool = bool;
        #[cfg(not(target_arch = "aarch64"))]
        type ObjcBool = i8;
        type InitBitmap = unsafe extern "C" fn(
            *mut c_void,
            *mut c_void,
            *mut *mut u8,
            isize,
            isize,
            isize,
            isize,
            ObjcBool,
            ObjcBool,
            *const c_void,
            isize,
            isize,
        ) -> *mut c_void;
        objc_method!(fn bitmap_initializer(method: *mut c_void) -> Option<InitBitmap>);
        objc_method!(fn set_size(size: NSSize));

        let rep = unsafe {
            let class = cls(c"NSBitmapImageRep");
            let selector = sel(
                c"initWithBitmapDataPlanes:pixelsWide:pixelsHigh:bitsPerSample:samplesPerPixel:\
                  hasAlpha:isPlanar:colorSpaceName:bytesPerRow:bitsPerPixel:",
            );
            let Some(init) =
                bitmap_initializer(class, sel(c"instanceMethodForSelector:"), selector)
            else {
                return ptr::null_mut();
            };
            let alloc = send_ptr(class, c"alloc");
            if alloc.is_null() {
                return ptr::null_mut();
            }
            let rep = init(
                alloc,
                selector,
                ptr::null_mut(),
                WIDTH as isize,
                HEIGHT as isize,
                8,
                4,
                ObjcBool::from(true),
                ObjcBool::from(false),
                NSDeviceRGBColorSpace,
                (WIDTH * 4) as isize,
                32,
            );
            send_ptr(rep, c"autorelease")
        };
        let data = unsafe { send_ptr(rep, c"bitmapData") };
        if data.is_null() {
            return ptr::null_mut();
        }
        let mut pixels: Bitmap = [[[0; 4]; WIDTH]; HEIGHT];
        let ink = [0, 0, 0, if running { 255 } else { 192 }];
        draw_regents_crown(1, 5, 8, 9, |x, y| pixels[y][x] = ink);
        unsafe {
            data.cast::<Bitmap>().write(pixels);
            let image = alloc_init(image_class);
            if !image.is_null() {
                set_size(rep, sel(c"setSize:"), SIZE);
                set_size(image, sel(c"setSize:"), SIZE);
                send_void_ptr(image, c"addRepresentation:", rep);
            }
            send_ptr(image, c"autorelease")
        }
    }

    fn is_main_thread() -> bool {
        let c = cls(c"NSThread");
        !c.is_null() && unsafe { is_main(c, sel(c"isMainThread")) != 0 }
    }

    fn tray_dispatch_map() -> &'static Mutex<BTreeMap<usize, TrayEventCallback>> {
        static MAP: OnceLock<Mutex<BTreeMap<usize, TrayEventCallback>>> = OnceLock::new();
        MAP.get_or_init(|| Mutex::new(BTreeMap::new()))
    }

    unsafe extern "C" fn on_tray_menu_item(
        this: *mut c_void,
        _cmd: *mut c_void,
        sender: *mut c_void,
    ) {
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _pool = PoolGuard::push();
            if this.is_null() || sender.is_null() {
                return;
            }
            let Some(action) = TrayAction::from_tag(unsafe { send_isize(sender, c"tag") }) else {
                return;
            };
            if let Some(cb) = tray_dispatch_map()
                .lock()
                .ok()
                .and_then(|m| m.get(&(this as usize)).cloned())
            {
                cb(action);
            }
        }));
    }

    fn ensure_tray_target_class() -> *mut c_void {
        static CLS: OnceLock<usize> = OnceLock::new();
        *CLS.get_or_init(|| {
            let name = c"CloakNativeTrayTarget";
            let existing = unsafe { objc_lookUpClass(name.as_ptr()) };
            if !existing.is_null() {
                return existing as usize;
            }
            let ns_object = cls(c"NSObject");
            if ns_object.is_null() {
                return 0;
            }
            let c = unsafe { objc_allocateClassPair(ns_object, name.as_ptr(), 0) };
            if c.is_null() {
                return 0;
            }
            let imp = on_tray_menu_item as *const () as *const c_void;
            if unsafe { class_addMethod(c, sel(c"cloakTrayAction:"), imp, c"v@:@".as_ptr()) } == 0 {
                unsafe { objc_disposeClassPair(c) };
                return 0;
            }
            unsafe { objc_registerClassPair(c) };
            c as usize
        }) as *mut c_void
    }

    struct MacOsTrayInner {
        status_item: *mut c_void,
        menu: *mut c_void,
        target: *mut c_void,
        display_name: String,
        dev_badge: Option<String>,
        is_dev: bool,
        menu_populated: bool,
        last_state: Option<TrayMenuState>,
    }

    unsafe impl Send for MacOsTrayInner {}

    impl MacOsTrayInner {
        unsafe fn populate_menu(&mut self, entries: Vec<crate::TrayMenuEntry>) {
            unsafe { send_void(self.menu, c"removeAllItems") };
            let item_cls = cls(c"NSMenuItem");
            if item_cls.is_null() {
                return;
            }
            let (act, alloc_s, init_s, sep_s, add_s, tgt_s, tag_s, en_s) = (
                sel(c"cloakTrayAction:"),
                sel(c"alloc"),
                sel(c"initWithTitle:action:keyEquivalent:"),
                sel(c"separatorItem"),
                sel(c"addItem:"),
                sel(c"setTarget:"),
                sel(c"setTag:"),
                sel(c"setEnabled:"),
            );
            for entry in entries {
                if entry.is_separator {
                    let sep = unsafe { msg_ptr(item_cls, sep_s) };
                    if !sep.is_null() {
                        unsafe { msg_void_ptr(self.menu, add_s, sep) };
                    }
                    continue;
                }
                let (Some(title), Some(key)) =
                    (CfStr::new(&entry.label), CfStr::new(entry.key_equivalent))
                else {
                    continue;
                };
                let alloc = unsafe { msg_ptr(item_cls, alloc_s) };
                if alloc.is_null() {
                    continue;
                }
                let mi = unsafe { msg_ptr_3(alloc, init_s, title.as_ptr(), act, key.as_ptr()) };
                if !mi.is_null() {
                    unsafe {
                        msg_void_ptr(mi, tgt_s, self.target);
                        msg_void_isize(mi, tag_s, entry.tag as isize);
                        msg_void_bool(mi, en_s, entry.enabled);
                        msg_void_ptr(self.menu, add_s, mi);
                        objc_release(mi);
                    }
                }
            }
            self.menu_populated = true;
        }

        unsafe fn apply_state(&mut self, state: &TrayMenuState) {
            if self.last_state.as_ref() == Some(state) {
                return;
            }
            let entries = build_native_tray_menu(state, true);
            let sel_enabled = sel(c"setEnabled:");
            let mut updated_in_place = self.menu_populated
                && self.last_state.as_ref().is_some_and(|old| {
                    build_native_tray_menu(old, true)
                        .iter()
                        .map(|e| e.tag)
                        .eq(entries.iter().map(|e| e.tag))
                });
            if updated_in_place {
                let sel_by_tag = sel(c"itemWithTag:");
                for entry in entries.iter().filter(|e| !e.is_separator) {
                    let mi = unsafe { msg_ptr_isize(self.menu, sel_by_tag, entry.tag as isize) };
                    if mi.is_null() {
                        updated_in_place = false;
                        break;
                    }
                    unsafe {
                        set_cf_str(mi, c"setTitle:", &entry.label);
                        msg_void_bool(mi, sel_enabled, entry.enabled);
                    }
                }
            }
            if !updated_in_place {
                unsafe { self.populate_menu(entries) };
            }
            let button = unsafe { send_ptr(self.status_item, c"button") };
            if button.is_null() {
                return;
            }
            let img_cls = cls(c"NSImage");
            let img = if !img_cls.is_null()
                && let Some(desc) = CfStr::new("Cloak")
            {
                let mut raw = if state.locked {
                    ptr::null_mut()
                } else {
                    unsafe { regents_crown_image(img_cls, state.door_running) }
                };
                if !raw.is_null() {
                    unsafe { send_void_ptr(raw, c"setAccessibilityDescription:", desc.as_ptr()) };
                } else if let Some(sym) =
                    CfStr::new(if state.locked { "lock.shield" } else { "crown" })
                {
                    raw = unsafe {
                        msg_ptr_2(
                            img_cls,
                            sel(c"imageWithSystemSymbolName:accessibilityDescription:"),
                            sym.as_ptr(),
                            desc.as_ptr(),
                        )
                    };
                }
                if !raw.is_null() {
                    unsafe { send_void_bool(raw, c"setTemplate:", true) };
                }
                raw
            } else {
                ptr::null_mut()
            };
            unsafe { send_void_ptr(button, c"setImage:", img) };
            let badge = self.dev_badge.as_deref().or(self.is_dev.then_some("DEV"));
            let (btn_title, img_pos) = match (badge, !img.is_null()) {
                (Some(b), true) => (format!(" {b}"), NS_IMAGE_LEADING),
                (Some(b), false) => (format!("Cloak {b}"), NS_NO_IMAGE),
                (None, true) => (String::new(), NS_IMAGE_ONLY),
                (None, false) => ("Cloak".into(), NS_NO_IMAGE),
            };
            let (door_line, _) = format_tray_door_status(state);
            let tooltip = if self.is_dev {
                format!(
                    "{} (isolated local test build) · {door_line}",
                    self.display_name
                )
            } else {
                format!(
                    "{} · {} · {door_line}",
                    self.display_name, state.profile_label
                )
            };
            unsafe {
                set_cf_str(button, c"setTitle:", &btn_title);
                msg_void_isize(button, sel(c"setImagePosition:"), img_pos);
                set_cf_str(button, c"setToolTip:", &tooltip);
            }
            self.last_state = Some(state.clone());
        }
    }

    pub struct MacOsNativeTray {
        inner: Mutex<Option<MacOsTrayInner>>,
        status: TrayStatus,
    }

    impl MacOsNativeTray {
        fn attach_inner(
            config: NativeTrayConfig,
            callback: TrayEventCallback,
        ) -> Result<(MacOsTrayInner, String), &'static str> {
            let _pool = PoolGuard::push();
            if !is_main_thread() {
                return Err("macOS menu bar item requires the main UI thread.");
            }
            if unsafe { NSApp }.is_null() {
                return Err("NSApplication is not initialized.");
            }
            let (bar_cls, menu_cls, target_cls) = (
                cls(c"NSStatusBar"),
                cls(c"NSMenu"),
                ensure_tray_target_class(),
            );
            if bar_cls.is_null() || menu_cls.is_null() || target_cls.is_null() {
                return Err("AppKit status bar classes are unavailable.");
            }
            let bar = unsafe { send_ptr(bar_cls, c"systemStatusBar") };
            if bar.is_null() {
                return Err("NSStatusBar.systemStatusBar returned null.");
            }
            let item = unsafe {
                msg_ptr_f64(
                    bar,
                    sel(c"statusItemWithLength:"),
                    NS_VARIABLE_STATUS_ITEM_LENGTH,
                )
            };
            if item.is_null() {
                return Err("macOS refused to allocate NSStatusItem.");
            }
            unsafe { objc_retain(item) };
            let (menu, target) = unsafe { (alloc_init(menu_cls), alloc_init(target_cls)) };
            if menu.is_null() || target.is_null() {
                unsafe {
                    for p in [menu, target] {
                        if !p.is_null() {
                            objc_release(p);
                        }
                    }
                    send_void_ptr(bar, c"removeStatusItem:", item);
                    objc_release(item);
                }
                return Err("Failed to allocate NSMenu or tray target.");
            }
            let bundle_id = if config.bundle_id.trim().is_empty() {
                super::MACOS_BUNDLE_ID_PROD
            } else {
                &config.bundle_id
            };
            let autosave = format!("{bundle_id}.statusItem");
            let dev_badge = config
                .dev_letter
                .filter(char::is_ascii_uppercase)
                .map(|c| format!("DEV {c}"));
            unsafe {
                set_cf_str(item, c"setAutosaveName:", &autosave);
                send_void_bool(menu, c"setAutoenablesItems:", false);
            }
            if let Ok(mut map) = tray_dispatch_map().lock() {
                map.insert(target as usize, callback);
            }
            let mut inner = MacOsTrayInner {
                status_item: item,
                menu,
                target,
                display_name: config.display_name,
                dev_badge,
                is_dev: config.is_dev || config.dev_letter.is_some(),
                menu_populated: false,
                last_state: None,
            };
            unsafe {
                inner.apply_state(&config.initial_state);
                send_void_ptr(inner.status_item, c"setMenu:", inner.menu);
                send_void_bool(inner.status_item, c"setVisible:", true);
            }
            Ok((inner, format!("macOS NSStatusItem ({autosave})")))
        }

        pub fn attach(config: NativeTrayConfig, callback: TrayEventCallback) -> Self {
            match Self::attach_inner(config, callback) {
                Ok((inner, detail)) => Self {
                    inner: Mutex::new(Some(inner)),
                    status: TrayStatus::Attached {
                        backend: TrayBackend::TrayIconNative,
                        detail,
                    },
                },
                Err(reason) => Self {
                    inner: Mutex::new(None),
                    status: TrayStatus::Unavailable {
                        reason: reason.into(),
                    },
                },
            }
        }

        pub fn status(&self) -> TrayStatus {
            self.status.clone()
        }

        pub fn set_visible(&self, visible: bool) {
            if !is_main_thread() {
                return;
            }
            let _pool = PoolGuard::push();
            if let Ok(guard) = self.inner.lock()
                && let Some(inner) = guard.as_ref()
            {
                unsafe { send_void_bool(inner.status_item, c"setVisible:", visible) };
            }
        }

        pub fn update(&self, state: &TrayMenuState) {
            if !is_main_thread() {
                return;
            }
            let _pool = PoolGuard::push();
            if let Ok(mut guard) = self.inner.lock()
                && let Some(ref mut inner) = *guard
            {
                unsafe { inner.apply_state(state) };
            }
        }
    }

    fn release_tray_inner(inner: MacOsTrayInner) {
        let _pool = PoolGuard::push();
        unsafe {
            send_void_ptr(inner.status_item, c"setMenu:", ptr::null());
            let bar_cls = cls(c"NSStatusBar");
            if !bar_cls.is_null() {
                let bar = send_ptr(bar_cls, c"systemStatusBar");
                if !bar.is_null() {
                    send_void_ptr(bar, c"removeStatusItem:", inner.status_item);
                }
            }
            objc_release(inner.menu);
            objc_release(inner.target);
            objc_release(inner.status_item);
        }
    }

    unsafe extern "C" fn release_tray_inner_on_main(ctx: *mut c_void) {
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            if !ctx.is_null() {
                release_tray_inner(*unsafe { Box::from_raw(ctx.cast::<MacOsTrayInner>()) });
            }
        }));
    }

    impl Drop for MacOsNativeTray {
        fn drop(&mut self) {
            let Some(inner) = self.inner.lock().ok().and_then(|mut g| g.take()) else {
                return;
            };
            if let Ok(mut map) = tray_dispatch_map().lock() {
                map.remove(&(inner.target as usize));
            }
            if is_main_thread() {
                release_tray_inner(inner);
            } else {
                let raw = Box::into_raw(Box::new(inner)).cast::<c_void>();
                unsafe {
                    dispatch_async_f(
                        (&raw const _dispatch_main_q).cast(),
                        raw,
                        release_tray_inner_on_main,
                    );
                }
            }
        }
    }

    #[repr(C)]
    struct GlobalBlockDesc {
        _reserved: c_ulong,
        _size: c_ulong,
        _signature: *const c_char,
        _layout: *const c_void,
    }
    unsafe impl Sync for GlobalBlockDesc {}

    #[repr(C)]
    struct GlobalBlock<F> {
        _isa: *const c_void,
        _flags: c_int,
        _reserved: c_int,
        _invoke: F,
        _descriptor: *const GlobalBlockDesc,
    }
    unsafe impl<F> Sync for GlobalBlock<F> {}

    type AuthFn = unsafe extern "C" fn(*mut c_void, i8, *mut c_void);
    type ErrFn = unsafe extern "C" fn(*mut c_void, *mut c_void);

    unsafe extern "C" fn noop_auth(_: *mut c_void, _: i8, _: *mut c_void) {}
    unsafe extern "C" fn noop_err(_: *mut c_void, _: *mut c_void) {}

    #[cfg(target_arch = "aarch64")]
    const AUTH_SIG: &CStr = c"v20@?0B8@\"NSError\"12";
    #[cfg(not(target_arch = "aarch64"))]
    const AUTH_SIG: &CStr = c"v20@?0c8@\"NSError\"12";

    static AUTH_DESC: GlobalBlockDesc = GlobalBlockDesc {
        _reserved: 0,
        _size: std::mem::size_of::<GlobalBlock<AuthFn>>() as c_ulong,
        _signature: AUTH_SIG.as_ptr(),
        _layout: ptr::null(),
    };
    static ERR_DESC: GlobalBlockDesc = GlobalBlockDesc {
        _reserved: 0,
        _size: std::mem::size_of::<GlobalBlock<ErrFn>>() as c_ulong,
        _signature: c"v16@?0@\"NSError\"8".as_ptr(),
        _layout: ptr::null(),
    };
    static AUTH_BLOCK: GlobalBlock<AuthFn> = GlobalBlock {
        _isa: (&raw const _NSConcreteGlobalBlock).cast(),
        _flags: BLOCK_IS_GLOBAL | BLOCK_HAS_SIGNATURE,
        _reserved: 0,
        _invoke: noop_auth,
        _descriptor: &raw const AUTH_DESC,
    };
    static ERR_BLOCK: GlobalBlock<ErrFn> = GlobalBlock {
        _isa: (&raw const _NSConcreteGlobalBlock).cast(),
        _flags: BLOCK_IS_GLOBAL | BLOCK_HAS_SIGNATURE,
        _reserved: 0,
        _invoke: noop_err,
        _descriptor: &raw const ERR_DESC,
    };
    static UN_AUTH_OPTIONS_REQUESTED: AtomicUsize = AtomicUsize::new(0);

    fn has_main_bundle_identifier() -> bool {
        let c = cls(c"NSBundle");
        let bundle = if c.is_null() {
            ptr::null_mut()
        } else {
            unsafe { send_ptr(c, c"mainBundle") }
        };
        if bundle.is_null() {
            return false;
        }
        let bid = unsafe { send_ptr(bundle, c"bundleIdentifier") };
        if bid.is_null() || unsafe { send_isize(bid, c"length") } <= 0 {
            return false;
        }
        let path = unsafe { send_ptr(bundle, c"bundlePath") };
        !path.is_null()
            && CfStr::new(".app")
                .is_some_and(|s| unsafe { has_suffix(path, sel(c"hasSuffix:"), s.as_ptr()) != 0 })
    }

    objc_method!(fn change_login_item(error: *mut *mut c_void) -> i8);

    #[derive(Clone, Copy, Default, PartialEq, Eq)]
    pub enum LoginItem {
        #[default]
        Unavailable,
        Off,
        On,
        NeedsApproval,
    }

    impl LoginItem {
        fn service_class() -> *mut c_void {
            static FW: OnceLock<bool> = OnceLock::new();
            let ok = load_framework(
                &FW,
                c"/System/Library/Frameworks/ServiceManagement.framework/ServiceManagement",
            );
            if !ok || !has_main_bundle_identifier() {
                ptr::null_mut()
            } else {
                cls(c"SMAppService")
            }
        }

        pub fn current() -> Self {
            Self::update(None)
        }

        pub fn set(enabled: bool) -> Self {
            Self::update(Some(enabled))
        }

        fn update(change: Option<bool>) -> Self {
            let _pool = PoolGuard::push();
            let class = Self::service_class();
            let service = if class.is_null() {
                ptr::null_mut()
            } else {
                unsafe { send_ptr(class, c"mainAppService") }
            };
            if service.is_null() {
                return Self::Unavailable;
            }
            if let Some(enabled) = change {
                let action = if enabled {
                    c"registerAndReturnError:"
                } else {
                    c"unregisterAndReturnError:"
                };
                unsafe { change_login_item(service, sel(action), ptr::null_mut()) };
            }
            match unsafe { send_isize(service, c"status") } {
                0 | 3 => Self::Off,
                1 => Self::On,
                2 => Self::NeedsApproval,
                _ => Self::Unavailable,
            }
        }

        pub fn open_settings() {
            let _pool = PoolGuard::push();
            let class = Self::service_class();
            if !class.is_null() {
                unsafe { send_void(class, c"openSystemSettingsLoginItems") };
            }
        }
    }

    objc_method!(fn request_authorization(options: usize, completion: *const GlobalBlock<AuthFn>));
    objc_method!(fn add_notification(request: *mut c_void, completion: *const GlobalBlock<ErrFn>));

    fn try_post_user_notification(id: &str, title: &str, body: &str, play_sound: bool) -> bool {
        static FW: OnceLock<bool> = OnceLock::new();
        if !has_main_bundle_identifier()
            || !load_framework(
                &FW,
                c"/System/Library/Frameworks/UserNotifications.framework/UserNotifications",
            )
        {
            return false;
        }
        let (center_cls, content_cls, req_cls) = (
            cls(c"UNUserNotificationCenter"),
            cls(c"UNMutableNotificationContent"),
            cls(c"UNNotificationRequest"),
        );
        if center_cls.is_null() || content_cls.is_null() || req_cls.is_null() {
            return false;
        }
        let center = unsafe { send_ptr(center_cls, c"currentNotificationCenter") };
        if center.is_null() {
            return false;
        }
        let auth_opts = UN_AUTH_OPTION_ALERT | if play_sound { UN_AUTH_OPTION_SOUND } else { 0 };
        if (UN_AUTH_OPTIONS_REQUESTED.fetch_or(auth_opts, Ordering::SeqCst) & auth_opts)
            != auth_opts
        {
            unsafe {
                request_authorization(
                    center,
                    sel(c"requestAuthorizationWithOptions:completionHandler:"),
                    auth_opts,
                    &raw const AUTH_BLOCK,
                );
            }
        }
        let content = unsafe { alloc_init(content_cls) };
        let Some(ns_id) = (!content.is_null()).then(|| CfStr::new(id)).flatten() else {
            if !content.is_null() {
                unsafe { objc_release(content) };
            }
            return false;
        };
        let sound = if play_sound {
            let sc = cls(c"UNNotificationSound");
            if sc.is_null() {
                ptr::null()
            } else {
                unsafe { send_ptr(sc, c"defaultSound") }.cast_const()
            }
        } else {
            ptr::null()
        };
        unsafe {
            set_cf_str(content, c"setTitle:", title);
            set_cf_str(content, c"setBody:", body);
            send_void_ptr(content, c"setSound:", sound);
        }
        let req = unsafe {
            msg_ptr_3(
                req_cls,
                sel(c"requestWithIdentifier:content:trigger:"),
                ns_id.as_ptr(),
                content,
                ptr::null(),
            )
        };
        unsafe { objc_release(content) };
        if req.is_null() {
            return false;
        }
        unsafe {
            add_notification(
                center,
                sel(c"addNotificationRequest:withCompletionHandler:"),
                req,
                &raw const ERR_BLOCK,
            );
        }
        true
    }

    pub(super) fn post_macos_redacted_notification(
        id: &str,
        title: &str,
        body: &str,
        play_sound: bool,
    ) -> Result<(), PlatformError> {
        let _pool = PoolGuard::push();
        if try_post_user_notification(id, title, body, play_sound) {
            return Ok(());
        }
        let display_line = if play_sound {
            "display notification (item 1 of argv) with title (item 2 of argv) sound name \"default\""
        } else {
            "display notification (item 1 of argv) with title (item 2 of argv)"
        };
        let status = Command::new("/usr/bin/osascript")
            .args([
                "-e",
                "on run argv",
                "-e",
                display_line,
                "-e",
                "end run",
                "--",
                body,
                title,
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map_err(|e| {
                PlatformError::Unavailable(format!("osascript notification failed: {e}"))
            })?;
        if status.success() {
            Ok(())
        } else {
            Err(PlatformError::Unavailable(format!(
                "macOS notification exited with status {:?}",
                status.code()
            )))
        }
    }
}

#[cfg(target_os = "macos")]
pub use macos_native_shell::{LoginItem, MacOsNativeTray};

#[cfg(target_os = "macos")]
pub(crate) fn post_macos_redacted_notification(
    id: &str,
    title: &str,
    body: &str,
    play_sound: bool,
) -> Result<(), PlatformError> {
    macos_native_shell::post_macos_redacted_notification(id, title, body, play_sound)
}
