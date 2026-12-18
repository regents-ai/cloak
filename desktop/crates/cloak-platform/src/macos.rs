//! macOS platform adapters: Keychain (Data Protection + non-destructive login fallback),
//! Apple Secure Enclave `ShieldedSecureEnclaveEnvelope` unwrap, Touch ID presence,
//! `tray-icon` / `NSStatusItem`, Seatbelt + Virtualization.framework confinement,
//! and exact 14 App Intents + 7 AppleScript (`Cloak Suite` / `RCLK`) bridges.

use crate::{
    ClipboardSafetyPosture, ConfinementAdapter, ConfinementPlan, ConfinementStatus,
    GlobalHotkeySpec, HardwareCustodyUnwrap, OwnerPresenceAuth, OwnerPresenceResult,
    PlatformAutomationAction, PlatformError, SandboxBackend, SecretVault,
    ShieldedSecureEnclaveEnvelope, normalize_hotkey_key_name,
};
use serde::{Deserialize, Serialize};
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
        let home = std::env::var("CFFIXED_USER_HOME")
            .ok()
            .filter(|s| !s.is_empty())
            .or_else(|| std::env::var("HOME").ok().filter(|s| !s.is_empty()));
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
            let operation = match lookup {
                KeychainLookup::Password => {
                    cmd.arg("-w");
                    "security lookup failed"
                }
                KeychainLookup::Metadata => "security metadata lookup",
            };
            let out = cmd
                .output()
                .map_err(|e| PlatformError::Storage(format!("{operation}: {e}")))?;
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
        if self.read_only {
            return Err(PlatformError::Storage(
                "refusing write on read-only macOS Keychain migration handle".into(),
            ));
        }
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
            // Deliver secret via stdin to `/usr/bin/security -i` so secret never enters argv.
            // Hex `-X` preserves arbitrary UTF-8 (including newlines) safely.
            let esc = |s: &str| s.replace('\\', "\\\\").replace('"', "\\\"");
            let secret_arg = if value.is_empty() {
                "-w \"\"".to_owned()
            } else {
                let mut hex_val = String::with_capacity(value.len() * 2);
                for b in value.as_bytes() {
                    let _ = write!(hex_val, "{b:02x}");
                }
                format!("-X {hex_val}")
            };
            let mut child = std::process::Command::new("/usr/bin/security")
                .arg("-i")
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::piped())
                .spawn()
                .map_err(|e| PlatformError::Storage(format!("security spawn: {e}")))?;
            if let Some(mut stdin) = child.stdin.take() {
                let cmd = format!(
                    "add-generic-password -U -s \"{}\" -a \"{}\" {secret_arg}\n",
                    esc(&svc),
                    esc(account)
                );
                stdin
                    .write_all(cmd.as_bytes())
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
            let _ = (service, account, value);
            Err(PlatformError::Unsupported("non-macOS host"))
        }
    }

    fn delete_secret(&self, service: &str, account: &str) -> Result<bool, PlatformError> {
        if self.read_only {
            return Err(PlatformError::Storage(
                "refusing delete on read-only macOS Keychain migration handle".into(),
            ));
        }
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
            let _ = (service, account);
            Err(PlatformError::Unsupported("non-macOS host"))
        }
    }
}

fn validate_keychain_field(raw: &str, allow_empty: bool) -> Result<(), PlatformError> {
    if (!allow_empty && raw.trim().is_empty()) || raw.chars().any(|c| c.is_control()) {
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
    if code == Some(50) || code == Some(53) {
        return Err(PlatformError::StoreLocked(
            "macOS Keychain could not be opened or is missing".into(),
        ));
    }
    if code == Some(51) {
        return Err(PlatformError::AuthDenied(
            "macOS Keychain authentication failed".into(),
        ));
    }
    if stderr.contains("User interaction is not allowed")
        || stderr.contains("locked")
        || code == Some(36)
    {
        return Err(PlatformError::StoreLocked(
            "macOS Keychain is locked or denied".into(),
        ));
    }
    if stderr.contains("User canceled") || code == Some(128) {
        return Err(PlatformError::AuthDenied(
            "macOS Keychain authorization was cancelled".into(),
        ));
    }
    Err(PlatformError::Storage(format!(
        "macOS Keychain read refused (status {code:?})"
    )))
}

#[derive(Debug, Default, Clone)]
pub struct MacOsSecureEnclaveUnwrapper;

impl HardwareCustodyUnwrap for MacOsSecureEnclaveUnwrapper {
    fn is_hardware_enclave_available(&self) -> bool {
        cfg!(all(target_os = "macos", target_arch = "aarch64"))
    }

    fn unwrap_secure_enclave(
        &self,
        envelope: &ShieldedSecureEnclaveEnvelope,
    ) -> Result<Vec<u8>, PlatformError> {
        envelope.validate()?;
        if !self.is_hardware_enclave_available() {
            return Err(PlatformError::Unavailable(
                "Apple Secure Enclave requires Apple Silicon macOS".into(),
            ));
        }
        Err(PlatformError::Unavailable(format!(
            "Secure Enclave unwrap for '{}' requires signed Keychain group '{}'",
            envelope.key_tag, MACOS_KEYCHAIN_ACCESS_GROUP
        )))
    }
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
    let detail_text = detail.map(str::trim).filter(|s| !s.is_empty());
    let fallback = |msg: &str| detail_text.unwrap_or(msg).to_owned();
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

fn sanitize_presence_reason(reason: &str) -> Result<String, PlatformError> {
    let cleaned: String = reason
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        return Err(PlatformError::InvalidInput(
            "Touch ID requires a reason".into(),
        ));
    }
    Ok(trimmed.chars().take(256).collect())
}

impl OwnerPresenceAuth for MacOsTouchIdAuth {
    fn verify_presence(
        &self,
        reason: &str,
        auth_generation: u64,
    ) -> Result<OwnerPresenceResult, PlatformError> {
        let prompt = sanitize_presence_reason(reason)?;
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
    fn objc_getClass(name: *const c_char) -> *mut c_void;
    fn objc_msgSend();
    fn objc_release(obj: *mut c_void);
}

// Each selector needs its exact ABI, including the register class of floating-point
// arguments. Generate typed, unsafe calls without repeating the cast at every use.
#[cfg(target_os = "macos")]
macro_rules! objc_method {
    ($vis:vis fn $name:ident($($arg:ident: $ty:ty),*) $(-> $ret:ty)?) => {
        $vis unsafe fn $name(obj: *mut c_void, selector: *mut c_void, $($arg: $ty),*) $(-> $ret)? {
            type Method = unsafe extern "C" fn(*mut c_void, *mut c_void, $($ty),*) $(-> $ret)?;
            let send = unsafe { std::mem::transmute::<unsafe extern "C" fn(), Method>(objc_msgSend) };
            unsafe { send(obj, selector, $($arg),*) }
        }
    };
}

#[cfg(target_os = "macos")]
mod objc {
    use super::objc_msgSend;
    use std::ffi::{CStr, c_char, c_void};

    const K_CF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        static kCFAllocatorDefault: *const c_void;
        fn CFStringCreateWithBytes(
            alloc: *const c_void,
            bytes: *const u8,
            num_bytes: isize,
            encoding: u32,
            is_external_representation: u8,
        ) -> *const c_void;
        fn CFRelease(cf: *const c_void);
    }

    #[link(name = "objc", kind = "dylib")]
    unsafe extern "C" {
        fn sel_registerName(name: *const c_char) -> *mut c_void;
        fn objc_autoreleasePoolPush() -> *mut c_void;
        fn objc_autoreleasePoolPop(pool: *mut c_void);
    }

    pub(super) struct PoolGuard(*mut c_void);

    impl PoolGuard {
        pub(super) fn push() -> Self {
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

    pub(super) struct CfStr(*const c_void);

    impl CfStr {
        pub(super) fn new(s: &str) -> Option<Self> {
            Self::try_new(s).ok().flatten()
        }

        pub(super) fn try_new(s: &str) -> Result<Option<Self>, std::num::TryFromIntError> {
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
            Ok((!raw.is_null()).then_some(Self(raw)))
        }

        pub(super) fn as_ptr(&self) -> *const c_void {
            self.0
        }
    }

    impl Drop for CfStr {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe { CFRelease(self.0) };
            }
        }
    }

    pub(super) fn sel(name: &CStr) -> *mut c_void {
        unsafe { sel_registerName(name.as_ptr()) }
    }

    objc_method!(pub(super) fn msg_ptr() -> *mut c_void);
    objc_method!(pub(super) fn msg_void());
    objc_method!(pub(super) fn msg_isize() -> isize);

    pub(super) unsafe fn alloc_init(cls: *mut c_void) -> *mut c_void {
        let alloc = unsafe { msg_ptr(cls, sel(c"alloc")) };
        if alloc.is_null() {
            return alloc;
        }
        unsafe { msg_ptr(alloc, sel(c"init")) }
    }
}

#[cfg(target_os = "macos")]
mod macos_la {
    use super::objc::{CfStr, PoolGuard, alloc_init, msg_isize, msg_ptr, msg_void, sel};
    use super::{classify_la_error, objc_getClass, objc_msgSend, objc_release};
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
                unsafe { msg_void(self.0, sel(c"invalidate")) };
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
        copy_helper: unsafe extern "C" fn(dst: *mut c_void, src: *const c_void),
        dispose_helper: unsafe extern "C" fn(src: *mut c_void),
    }

    #[repr(C)]
    struct LaReplyBlock {
        isa: *const c_void,
        flags: c_int,
        reserved: c_int,
        invoke: unsafe extern "C" fn(block: *mut LaReplyBlock, success: i8, error: *mut c_void),
        descriptor: *const BlockDescriptor,
        state: *const LaReplyState,
    }

    unsafe extern "C" fn la_reply_copy(_dst: *mut c_void, src: *const c_void) {
        let src_block = unsafe { &*(src as *const LaReplyBlock) };
        if !src_block.state.is_null() {
            unsafe { Arc::increment_strong_count(src_block.state) };
        }
    }

    unsafe extern "C" fn la_reply_dispose(src: *mut c_void) {
        let src_block = unsafe { &*(src as *const LaReplyBlock) };
        if !src_block.state.is_null() {
            drop(unsafe { Arc::from_raw(src_block.state) });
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
                self.0 = ptr::null();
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
        let code = unsafe { msg_isize(err, sel(c"code")) };
        let desc = unsafe { msg_ptr(err, sel(c"localizedDescription")) };
        if desc.is_null() {
            return (Some(code), None);
        }
        let text = unsafe { msg_utf8(desc, sel(c"UTF8String")) };
        let detail = (!text.is_null()).then(|| {
            unsafe { CStr::from_ptr(text) }
                .to_string_lossy()
                .into_owned()
        });
        (Some(code), detail)
    }

    pub(super) fn evaluate_device_owner(
        reason: &str,
        allow_passcode_fallback: bool,
        auth_generation: u64,
    ) -> Result<OwnerPresenceResult, PlatformError> {
        let _pool = PoolGuard::push();
        // Force LocalAuthentication.framework symbol reference so ld64 records LC_LOAD_DYLIB.
        let domain = unsafe { LAErrorDomain };
        if domain.is_null() {
            return Err(PlatformError::Unavailable(
                "LocalAuthentication.framework is unavailable on this Mac.".into(),
            ));
        }

        let cls = unsafe { objc_getClass(c"LAContext".as_ptr()) };
        if cls.is_null() {
            return Err(PlatformError::Unavailable(
                "LocalAuthentication LAContext class is unavailable.".into(),
            ));
        }
        let ctx_ptr = unsafe { alloc_init(cls) };
        if ctx_ptr.is_null() {
            return Err(PlatformError::Unavailable(
                "failed to initialize LAContext.".into(),
            ));
        }
        let ctx = OwnedLaContext(ctx_ptr);

        // Always require fresh presence (zero silent reuse window).
        let reuse = sel(c"setTouchIDAuthenticationAllowableReuseDuration:");
        unsafe { set_reuse_duration(ctx.0, reuse, 0.0) };

        let policy = if allow_passcode_fallback {
            LA_POLICY_DEVICE_OWNER
        } else {
            LA_POLICY_BIOMETRICS
        };

        let mut can_err = ptr::null_mut();
        let can_eval = unsafe {
            can_evaluate(
                ctx.0,
                sel(c"canEvaluatePolicy:error:"),
                policy,
                &mut can_err,
            )
        };
        if can_eval == 0 {
            let (code, desc) = extract_ns_error(can_err);
            return Err(classify_la_error(code, desc.as_deref()));
        }

        let biometry_type = unsafe { msg_isize(ctx.0, sel(c"biometryType")) };
        let mechanism = if biometry_type != 0 {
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

        let sel_eval = sel(c"evaluatePolicy:localizedReason:reply:");
        unsafe { evaluate(ctx.0, sel_eval, policy, cf_reason.as_ptr(), &mut block) };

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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MacOsTrayAdapter {
    pub bundle_id: String,
    pub dev_letter: Option<char>,
    pub dock_visible: bool,
    pub menu_bar_visible: bool,
}

impl MacOsTrayAdapter {
    pub fn status_item_autosave_name(&self) -> String {
        format!("{}.statusItem", self.bundle_id)
    }

    pub fn dev_badge_title(&self) -> Option<String> {
        self.dev_letter
            .filter(|c| c.is_ascii_uppercase())
            .map(|c| format!("DEV {c}"))
    }
}

crate::impl_owned_clipboard_guard!(MacOsClipboardGuard);

impl MacOsClipboardGuard {
    pub fn safety_posture(&self) -> ClipboardSafetyPosture {
        ClipboardSafetyPosture {
            backend: "NSPasteboard (changeCount + SHA-256 ownership)".into(),
            tracks_ownership_sequence: true,
            excludes_os_history: true,
            wayland_data_control_restricted: false,
            summary: "Marks secrets transient and clears only Cloak-owned pasteboard items.".into(),
        }
    }
}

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
        for ro in &plan.read_only_paths {
            let safe = validate_seatbelt_path(ro)?;
            lines.push(format!("(allow file-read* (subpath \"{safe}\"))"));
        }
        for rw in &plan.scratch_rw_paths {
            let safe = validate_seatbelt_path(rw)?;
            lines.push(format!(
                "(allow file-read* file-write* (subpath \"{safe}\"))"
            ));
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
pub struct MacOsAppIntentSpec {
    pub struct_name: &'static str,
    pub title: &'static str,
    pub category: &'static str,
    pub foreground: bool,
    pub accepts_prompt_text: bool,
}

const fn intent(
    struct_name: &'static str,
    title: &'static str,
    category: &'static str,
    foreground: bool,
) -> MacOsAppIntentSpec {
    MacOsAppIntentSpec {
        struct_name,
        title,
        category,
        foreground,
        accepts_prompt_text: false,
    }
}

/// Exact 14 control-only App Intents matching `app/Sources/RegentsCloak/CloakIntents.swift`.
pub const MACOS_APP_INTENTS: &[MacOsAppIntentSpec] = &[
    intent("StartCloakIntent", "Start Cloak", "Privacy Controls", false),
    intent("PauseCloakIntent", "Pause Cloak", "Privacy Controls", false),
    intent(
        "ToggleCoverTrafficIntent",
        "Toggle Cover Traffic",
        "Privacy Controls",
        false,
    ),
    intent("NewPrivateChatIntent", "New Chat", "Chat", true),
    intent(
        "OpenCloakFundsIntent",
        "Open Cloak Funds",
        "Navigation",
        true,
    ),
    intent(
        "TakeCloakTourIntent",
        "Open Cloak Welcome",
        "Navigation",
        true,
    ),
    intent(
        "OpenCloakSettingsIntent",
        "Open Cloak Settings",
        "Navigation",
        true,
    ),
    intent(
        "GetCloakStatusIntent",
        "Get Cloak Status",
        "Privacy Controls",
        false,
    ),
    intent(
        "IsCloakRunningIntent",
        "Is Cloak Running",
        "Privacy Controls",
        false,
    ),
    intent(
        "SwitchSecurityProfileIntent",
        "Switch Cloak Security Profile",
        "Privacy Controls",
        false,
    ),
    intent(
        "ScrubSecretsIntent",
        "Scrub Secrets with Cloak",
        "Privacy Controls",
        false,
    ),
    intent("OpenQuickBarIntent", "Open Cloak Quick Bar", "Chat", true),
    intent(
        "UnloadLocalModelsIntent",
        "Unload Local Models",
        "Privacy Controls",
        false,
    ),
    intent(
        "OpenVoiceNotesIntent",
        "Open Cloak Voice Notes",
        "Navigation",
        true,
    ),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MacOsAppleScriptSpec {
    pub command_name: &'static str,
    pub four_char_code: &'static str,
    pub cocoa_class: &'static str,
}

const fn script(
    command_name: &'static str,
    four_char_code: &'static str,
    cocoa_class: &'static str,
) -> MacOsAppleScriptSpec {
    MacOsAppleScriptSpec {
        command_name,
        four_char_code,
        cocoa_class,
    }
}

/// Exact 7 control-only AppleScript commands from `app/RegentsCloak.sdef` (`Cloak Suite` / `RCLK`).
pub const MACOS_APPLESCRIPT_COMMANDS: &[MacOsAppleScriptSpec] = &[
    script("start", "RCLKstrt", "CloakStartCommand"),
    script("pause", "RCLKpaus", "CloakPauseCommand"),
    script("show chat", "RCLKshch", "CloakShowChatCommand"),
    script("show agents", "RCLKshag", "CloakShowAgentsCommand"),
    script("show darkbloom", "RCLKshdb", "CloakShowDarkbloomCommand"),
    script("show details", "RCLKshdt", "CloakShowDetailsCommand"),
    script("show settings", "RCLKshst", "CloakShowSettingsCommand"),
];

pub struct MacOsAutomationBridge;

impl MacOsAutomationBridge {
    pub fn map_intent(
        struct_name: &str,
        arg: Option<&str>,
    ) -> Result<PlatformAutomationAction, PlatformError> {
        match struct_name {
            "StartCloakIntent" => Ok(PlatformAutomationAction::StartCloak),
            "PauseCloakIntent" => Ok(PlatformAutomationAction::PauseCloak),
            "ToggleCoverTrafficIntent" => Ok(PlatformAutomationAction::ToggleCoverTraffic),
            "NewPrivateChatIntent" => Ok(PlatformAutomationAction::OpenNewChat {
                mode_hint: arg.map(ToOwned::to_owned),
            }),
            "OpenCloakFundsIntent" => Ok(PlatformAutomationAction::OpenFunds),
            "TakeCloakTourIntent" => Ok(PlatformAutomationAction::OpenWelcomeTour),
            "OpenCloakSettingsIntent" => Ok(PlatformAutomationAction::OpenSettings),
            "GetCloakStatusIntent" => Ok(PlatformAutomationAction::QueryStatus),
            "IsCloakRunningIntent" => Ok(PlatformAutomationAction::QueryIsRunning),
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
                Ok(PlatformAutomationAction::SwitchSecurityProfile {
                    profile_wire: wire.into(),
                })
            }
            "ScrubSecretsIntent" => match arg {
                Some(text) => Ok(PlatformAutomationAction::ScrubText {
                    text: text.to_owned(),
                }),
                None => Err(PlatformError::InvalidInput("Provide text to scrub.".into())),
            },
            "OpenQuickBarIntent" => Ok(PlatformAutomationAction::OpenQuickBar),
            "UnloadLocalModelsIntent" => Ok(PlatformAutomationAction::UnloadLocalModels),
            "OpenVoiceNotesIntent" => Ok(PlatformAutomationAction::OpenVoiceNotes),
            other => Err(PlatformError::InvalidInput(format!(
                "unregistered macOS App Intent '{other}'"
            ))),
        }
    }

    pub fn map_applescript(command: &str) -> Result<PlatformAutomationAction, PlatformError> {
        match command.trim().to_ascii_lowercase().as_str() {
            "start" => Ok(PlatformAutomationAction::StartCloak),
            "pause" => Ok(PlatformAutomationAction::PauseCloak),
            "show chat" => Ok(PlatformAutomationAction::ShowChat),
            "show agents" => Ok(PlatformAutomationAction::ShowAgents),
            "show darkbloom" => Ok(PlatformAutomationAction::ShowDarkbloom),
            "show details" => Ok(PlatformAutomationAction::ShowDetails),
            "show settings" => Ok(PlatformAutomationAction::OpenSettings),
            other => Err(PlatformError::InvalidInput(format!(
                "unregistered AppleScript verb '{other}'"
            ))),
        }
    }
}

#[cfg(target_os = "macos")]
pub mod automation {
    use super::{MACOS_APPLESCRIPT_COMMANDS, MacOsAutomationBridge, PlatformAutomationAction};
    use std::collections::VecDeque;
    use std::ffi::{CStr, CString, c_char, c_void};
    use std::sync::{LazyLock, Mutex};
    use std::task::{Poll, Waker};
    use std::time::{Duration, Instant};

    pub enum Reply {
        Done,
        Bool(bool),
        Text(String),
        Refused(&'static str),
    }

    type ReplyFn = extern "C" fn(*mut c_void, u64, i32, *const c_char);

    struct Callback {
        send: ReplyFn,
        context: usize,
        id: u64,
    }

    impl Callback {
        fn reply(self, result: Reply) {
            let (status, payload) = match result {
                Reply::Done => (0, String::new()),
                Reply::Bool(value) => (1, value.to_string()),
                Reply::Text(text) => (2, text),
                Reply::Refused(reason) => (3, reason.to_owned()),
            };
            let context = self.context as *mut c_void;
            match CString::new(payload) {
                Ok(text) => (self.send)(context, self.id, status, text.as_ptr()),
                Err(_) => (self.send)(context, self.id, 3, c"Invalid reply text.".as_ptr()),
            }
        }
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

    // One timer for the whole FIFO, independent of startup and the main run loop.
    fn expire_requests() {
        loop {
            let mut queue = QUEUE.lock().unwrap();
            let Some(first) = queue.pending.front() else {
                queue.timing = false;
                return;
            };
            let remaining = first.expires.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                let request = queue.pending.pop_front().unwrap();
                drop(queue);
                request.callback.reply(Reply::Refused(TIMEOUT));
            } else {
                drop(queue);
                std::thread::sleep(remaining);
            }
        }
    }

    /// # Safety
    /// Swift lends NUL-terminated UTF-8 for this call and transfers one retained reply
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
        let callback = Callback {
            send: reply_fn,
            context: reply_ctx as usize,
            id: req_id,
        };
        let string = |ptr: *const c_char| {
            (!ptr.is_null())
                .then(|| unsafe { CStr::from_ptr(ptr) }.to_str())
                .transpose()
        };
        let action = match (source, string(name), string(opt_arg)) {
            (0, Ok(Some(name)), Ok(arg)) => MacOsAutomationBridge::map_intent(name, arg),
            (1, Ok(Some(name)), Ok(None)) => {
                let verb = MACOS_APPLESCRIPT_COMMANDS
                    .iter()
                    .find(|spec| spec.cocoa_class == name)
                    .map_or(name, |spec| spec.command_name);
                MacOsAutomationBridge::map_applescript(verb)
            }
            _ => return callback.reply(Reply::Refused("Invalid Cloak action.")),
        };
        let Ok(action) = action else {
            return callback.reply(Reply::Refused("Check the action and its input."));
        };
        let mut queue = QUEUE.lock().unwrap();
        if queue.closed || queue.pending.len() >= 32 {
            drop(queue);
            return callback.reply(Reply::Refused("Cloak is unavailable. Try again."));
        }
        if !queue.timing {
            if std::thread::Builder::new().spawn(expire_requests).is_err() {
                drop(queue);
                return callback.reply(Reply::Refused("Cloak could not start this action."));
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
    }

    // The single GPUI consumer borrows the front slot until it finishes. Only the
    // winner of completion, timeout and shutdown can remove and invoke its callback.
    pub async fn next() -> Option<(u64, PlatformAutomationAction)> {
        std::future::poll_fn(|cx| {
            let mut queue = QUEUE.lock().unwrap();
            if queue.closed {
                return Poll::Ready(None);
            }
            if let Some(first) = queue.pending.front_mut() {
                return Poll::Ready(first.action.take().map(|action| (first.ticket, action)));
            }
            queue.consumer = Some(cx.waker().clone());
            Poll::Pending
        })
        .await
    }

    pub fn pending(ticket: u64) -> bool {
        QUEUE
            .lock()
            .unwrap()
            .pending
            .front()
            .is_some_and(|request| request.ticket == ticket && request.expires > Instant::now())
    }

    pub fn finish(ticket: u64, result: Reply) {
        let request = QUEUE
            .lock()
            .unwrap()
            .pending
            .pop_front_if(|r| r.ticket == ticket);
        if let Some(request) = request {
            let reply = if request.expires <= Instant::now() {
                Reply::Refused(TIMEOUT)
            } else {
                result
            };
            request.callback.reply(reply);
        }
    }

    pub fn shutdown() {
        let mut queue = QUEUE.lock().unwrap();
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
    const CMD_KEY: u32 = 1 << 8;
    const SHIFT_KEY: u32 = 1 << 9;
    const OPTION_KEY: u32 = 1 << 11;
    const CONTROL_KEY: u32 = 1 << 12;

    spec.validate()?;
    let mut mods = 0u32;
    for m in spec.normalized_modifiers() {
        match m.as_str() {
            "cmd" | "super" | "meta" => mods |= CMD_KEY,
            "shift" => mods |= SHIFT_KEY,
            "alt" => mods |= OPTION_KEY,
            "ctrl" => mods |= CONTROL_KEY,
            other => {
                return Err(PlatformError::InvalidInput(format!(
                    "unsupported macOS shortcut modifier '{other}'"
                )));
            }
        }
    }
    let key = normalize_hotkey_key_name(&spec.key);
    let key_code: u32 = match key.as_str() {
        "a" => 0,
        "s" => 1,
        "d" => 2,
        "f" => 3,
        "h" => 4,
        "g" => 5,
        "z" => 6,
        "x" => 7,
        "c" => 8,
        "v" => 9,
        "b" => 11,
        "q" => 12,
        "w" => 13,
        "e" => 14,
        "r" => 15,
        "y" => 16,
        "t" => 17,
        "1" => 18,
        "2" => 19,
        "3" => 20,
        "4" => 21,
        "6" => 22,
        "5" => 23,
        "=" => 24,
        "9" => 25,
        "7" => 26,
        "-" => 27,
        "8" => 28,
        "0" => 29,
        "]" => 30,
        "o" => 31,
        "u" => 32,
        "[" => 33,
        "i" => 34,
        "p" => 35,
        "enter" => 36,
        "l" => 37,
        "j" => 38,
        "'" => 39,
        "k" => 40,
        ";" => 41,
        "\\" => 42,
        "," => 43,
        "/" => 44,
        "n" => 45,
        "m" => 46,
        "." => 47,
        "tab" => 48,
        "space" => 49,
        "`" => 50,
        "backspace" => 51,
        "escape" => 53,
        "delete" => 117,
        "f1" => 122,
        "f2" => 120,
        "f3" => 99,
        "f4" => 118,
        "f5" => 96,
        "f6" => 97,
        "f7" => 98,
        "f8" => 100,
        "f9" => 101,
        "f10" => 109,
        "f11" => 103,
        "f12" => 111,
        "f13" => 105,
        "f14" => 107,
        "f15" => 113,
        "f16" => 106,
        "f17" => 64,
        "f18" => 79,
        "f19" => 80,
        "f20" => 90,
        "left" => 123,
        "right" => 124,
        "down" => 125,
        "up" => 126,
        other => {
            return Err(PlatformError::InvalidInput(format!(
                "key '{other}' cannot be bound as a macOS global hotkey"
            )));
        }
    };
    Ok((key_code, mods))
}

#[cfg(target_os = "macos")]
mod macos_carbon_hotkeys {
    use super::macos_carbon_key_for_spec;
    use crate::{
        GlobalHotkeyBackendStatus, GlobalHotkeyEvent, GlobalHotkeyRegistry, GlobalHotkeyScope,
        GlobalHotkeySpec, HotkeyEventCallback, PlatformError,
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
    const K_EVENT_HOT_KEY_EXCLUSIVE: u32 = 1 << 0;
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

    impl RegisteredCarbonHotkey {
        fn unregister(self) {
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
        _next_handler: *mut c_void,
        event: *mut c_void,
        user_data: *mut c_void,
    ) -> i32 {
        if event.is_null() || user_data.is_null() {
            return EVENT_NOT_HANDLED_ERR;
        }
        if unsafe { GetEventKind(event) } != K_EVENT_HOT_KEY_PRESSED {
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
        let action_opt = state
            .id_to_action
            .lock()
            .ok()
            .and_then(|map| map.get(&hk.id).cloned());
        if let Some(action_id) = action_opt {
            (state.callback)(GlobalHotkeyEvent { action_id });
            NO_ERR
        } else {
            EVENT_NOT_HANDLED_ERR
        }
    }

    /// Native macOS Carbon `RegisterEventHotKey` / `UnregisterEventHotKey` backend.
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
            let mut handler_ref: *mut c_void = ptr::null_mut();
            let status = if target.is_null() {
                EVENT_NOT_HANDLED_ERR
            } else {
                unsafe {
                    InstallEventHandler(
                        target,
                        carbon_hotkey_handler,
                        1,
                        &spec,
                        raw_state.cast_mut().cast::<c_void>(),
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
            let err = self.inner.lock().ok().and_then(|g| g.install_error);
            if let Some(code) = err {
                GlobalHotkeyBackendStatus {
                    scope: GlobalHotkeyScope::InAppOnly,
                    backend_label: "macOS Carbon HIToolbox".into(),
                    status_label: "In-app only (Carbon handler unavailable)".into(),
                    detail: format!(
                        "macOS Carbon hotkey event handler could not be installed (status {code}); \
                         shortcuts work inside Cloak windows only."
                    ),
                }
            } else {
                GlobalHotkeyBackendStatus {
                    scope: GlobalHotkeyScope::Global,
                    backend_label: "macOS Carbon RegisterEventHotKey".into(),
                    status_label: "Global (macOS Carbon)".into(),
                    detail: "Active across all apps via Carbon RegisterEventHotKey.".into(),
                }
            }
        }
    }

    impl GlobalHotkeyRegistry for MacOsCarbonHotkeyBackend {
        fn register(&self, mut spec: GlobalHotkeySpec) -> Result<(), PlatformError> {
            spec.modifiers = spec.normalized_modifiers();
            let (key_code, mods) = macos_carbon_key_for_spec(&spec)?;
            let mut g = self
                .inner
                .lock()
                .map_err(|_| PlatformError::Storage("macOS hotkey lock poisoned".into()))?;
            if let Some(code) = g.install_error {
                return Err(PlatformError::Unavailable(format!(
                    "macOS Carbon global hotkey handler unavailable (status {code})"
                )));
            }
            let chord = spec.canonical_chord();
            for (existing_id, existing) in &g.bindings {
                if existing_id != &spec.action_id && existing.spec.canonical_chord() == chord {
                    return Err(PlatformError::InvalidInput(format!(
                        "shortcut '{}' is already bound to '{}'",
                        spec.display_keys, existing_id
                    )));
                }
            }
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
            let mut new_ref: *mut c_void = ptr::null_mut();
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
            if let Some(prev) = old {
                prev.unregister();
            }
            Ok(())
        }

        fn unregister(&self, action_id: &str) -> Result<bool, PlatformError> {
            let mut g = self
                .inner
                .lock()
                .map_err(|_| PlatformError::Storage("macOS hotkey lock poisoned".into()))?;
            let Some(prev) = g.bindings.remove(action_id) else {
                return Ok(false);
            };
            if let Ok(mut map) = self.dispatch.id_to_action.lock() {
                map.remove(&prev.id);
            }
            prev.unregister();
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
                let bindings = std::mem::take(&mut g.bindings);
                if let Ok(mut map) = self.dispatch.id_to_action.lock() {
                    map.clear();
                }
                for (_, entry) in bindings {
                    entry.unregister();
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
    use super::objc::{CfStr, PoolGuard, alloc_init, msg_isize, msg_ptr, msg_void, sel};
    use super::{MacOsTrayAdapter, objc_getClass, objc_msgSend, objc_release};
    use crate::{
        NativeTrayConfig, PlatformError, TrayAction, TrayBackend, TrayEventCallback, TrayMenuState,
        TrayStatus, build_native_tray_menu, format_tray_door_status,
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
    const RTLD_LOCAL: c_int = 0;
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

    objc_method!(fn msg_void_ptr(arg: *const c_void));
    objc_method!(fn msg_void_i8(flag: i8));
    objc_method!(fn msg_void_isize(val: isize));
    objc_method!(fn msg_ptr_isize(val: isize) -> *mut c_void);
    objc_method!(fn msg_ptr_f64(val: f64) -> *mut c_void);
    objc_method!(fn msg_ptr_2(a: *const c_void, b: *const c_void) -> *mut c_void);
    objc_method!(fn msg_ptr_3(a: *const c_void, b: *const c_void, c: *const c_void) -> *mut c_void);
    objc_method!(fn has_suffix(suffix: *const c_void) -> i8);
    objc_method!(fn is_main() -> i8);

    /// Resolve AppKit's dynamic control accent to 0xRRGGBB for the current appearance.
    pub fn control_accent_rgb() -> Option<u32> {
        objc_method!(fn using_color_space(space: *mut c_void) -> *mut c_void);
        objc_method!(fn component() -> f64);

        let _pool = PoolGuard::push();
        // NSColor component accessors require a successful conversion to an RGB space.
        unsafe {
            let color_class = objc_getClass(c"NSColor".as_ptr());
            let space_class = objc_getClass(c"NSColorSpace".as_ptr());
            let accent = msg_ptr(color_class, sel(c"controlAccentColor"));
            let space = msg_ptr(space_class, sel(c"sRGBColorSpace"));
            let srgb = using_color_space(accent, sel(c"colorUsingColorSpace:"), space);
            let color = ptr::NonNull::new(srgb)?;
            let [r, g, b] = [c"redComponent", c"greenComponent", c"blueComponent"]
                .map(|name| (component(color.as_ptr(), sel(name)) * 255.).round() as u8);
            Some(u32::from_be_bytes([0, r, g, b]))
        }
    }

    unsafe fn msg_void_bool(obj: *mut c_void, s: *mut c_void, flag: bool) {
        unsafe { msg_void_i8(obj, s, i8::from(flag)) }
    }

    unsafe fn regents_crown_image(image_class: *mut c_void, running: bool) -> *mut c_void {
        #[repr(C)]
        struct NSSize(f64, f64);
        #[cfg(target_arch = "aarch64")]
        type ObjcBool = bool;
        #[cfg(not(target_arch = "aarch64"))]
        type ObjcBool = i8;
        type InitBitmap = unsafe extern "C" fn(
            object: *mut c_void,
            selector: *mut c_void,
            planes: *mut *mut u8,
            width: isize,
            height: isize,
            bits_per_sample: isize,
            samples_per_pixel: isize,
            has_alpha: ObjcBool,
            is_planar: ObjcBool,
            color_space: *const c_void,
            bytes_per_row: isize,
            bits_per_pixel: isize,
        ) -> *mut c_void;
        objc_method!(fn bitmap_initializer(method: *mut c_void) -> Option<InitBitmap>);
        objc_method!(fn set_size(size: NSSize));

        // AppKit owns the interleaved RGBA buffer when the planes argument is nil.
        let rep = unsafe {
            let class = objc_getClass(c"NSBitmapImageRep".as_ptr());
            let selector = sel(
                c"initWithBitmapDataPlanes:pixelsWide:pixelsHigh:bitsPerSample:samplesPerPixel:\
                  hasAlpha:isPlanar:colorSpaceName:bytesPerRow:bitsPerPixel:",
            );
            let Some(init) =
                bitmap_initializer(class, sel(c"instanceMethodForSelector:"), selector)
            else {
                return ptr::null_mut();
            };
            let alloc = msg_ptr(class, sel(c"alloc"));
            if alloc.is_null() {
                return ptr::null_mut();
            }
            let rep = init(
                alloc,
                selector,
                ptr::null_mut(),
                36,
                36,
                8,
                4,
                ObjcBool::from(true),
                ObjcBool::from(false),
                NSDeviceRGBColorSpace,
                36 * 4,
                32,
            );
            msg_ptr(rep, sel(c"autorelease"))
        };
        let data = unsafe { msg_ptr(rep, sel(c"bitmapData")) };
        if data.is_null() {
            return ptr::null_mut();
        }

        // cloak-ui-kit CROWN_13_BLOCKS, top down. Center 6 px squares with 1 px gaps.
        let mut pixels = [[[0u8; 4]; 36]; 36];
        let ink = [0, 0, 0, if running { 255 } else { 192 }];
        let rows: [&[usize]; 3] = [&[0, 2, 4], &[0, 1, 2, 3, 4], &[0, 1, 2, 3, 4]];
        for (row, columns) in rows.into_iter().enumerate() {
            let y = 8 + row * 7;
            for &col in columns {
                let x = 1 + col * 7;
                for line in &mut pixels[y..y + 6] {
                    line[x..x + 6].fill(ink);
                }
            }
        }
        // The image retains the representation, and the status button retains the image.
        unsafe {
            data.cast::<[[[u8; 4]; 36]; 36]>().write(pixels);
            let image = alloc_init(image_class);
            if !image.is_null() {
                set_size(rep, sel(c"setSize:"), NSSize(18.0, 18.0));
                set_size(image, sel(c"setSize:"), NSSize(18.0, 18.0));
                msg_void_ptr(image, sel(c"addRepresentation:"), rep);
            }
            msg_ptr(image, sel(c"autorelease"))
        }
    }

    fn is_main_thread() -> bool {
        let cls = unsafe { objc_getClass(c"NSThread".as_ptr()) };
        !cls.is_null() && unsafe { is_main(cls, sel(c"isMainThread")) != 0 }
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
            let tag = unsafe { msg_isize(sender, sel(c"tag")) };
            let Some(action) = TrayAction::from_tag(tag) else {
                return;
            };
            let cb = tray_dispatch_map()
                .lock()
                .ok()
                .and_then(|m| m.get(&(this as usize)).cloned());
            if let Some(cb) = cb {
                cb(action);
            }
        }));
    }

    fn ensure_tray_target_class() -> *mut c_void {
        static CLS: OnceLock<usize> = OnceLock::new();
        let raw = *CLS.get_or_init(|| {
            let name = c"CloakNativeTrayTarget";
            let existing = unsafe { objc_lookUpClass(name.as_ptr()) };
            if !existing.is_null() {
                return existing as usize;
            }
            let ns_object = unsafe { objc_getClass(c"NSObject".as_ptr()) };
            if ns_object.is_null() {
                return 0;
            }
            let cls = unsafe { objc_allocateClassPair(ns_object, name.as_ptr(), 0) };
            if cls.is_null() {
                return 0;
            }
            let imp = on_tray_menu_item as *const () as *const c_void;
            let added =
                unsafe { class_addMethod(cls, sel(c"cloakTrayAction:"), imp, c"v@:@".as_ptr()) };
            if added == 0 {
                unsafe { objc_disposeClassPair(cls) };
                return 0;
            }
            unsafe { objc_registerClassPair(cls) };
            cls as usize
        });
        raw as *mut c_void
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
        unsafe fn apply_state(&mut self, state: &TrayMenuState) {
            if self.last_state.as_ref() == Some(state) {
                return;
            }
            let entries = build_native_tray_menu(state, true);
            let sel_title = sel(c"setTitle:");
            let sel_enabled = sel(c"setEnabled:");
            let mut updated_in_place = self.menu_populated;
            if updated_in_place {
                let sel_by_tag = sel(c"itemWithTag:");
                for entry in entries.iter().filter(|e| !e.is_separator) {
                    let mi = unsafe { msg_ptr_isize(self.menu, sel_by_tag, entry.tag as isize) };
                    if mi.is_null() {
                        updated_in_place = false;
                        break;
                    }
                    if let Some(title) = CfStr::new(&entry.label) {
                        unsafe { msg_void_ptr(mi, sel_title, title.as_ptr()) };
                    }
                    unsafe { msg_void_bool(mi, sel_enabled, entry.enabled) };
                }
            }
            if !updated_in_place {
                unsafe { msg_void(self.menu, sel(c"removeAllItems")) };
                let item_cls = unsafe { objc_getClass(c"NSMenuItem".as_ptr()) };
                if !item_cls.is_null() {
                    let action_sel = sel(c"cloakTrayAction:");
                    let sel_alloc = sel(c"alloc");
                    let sel_init = sel(c"initWithTitle:action:keyEquivalent:");
                    let sel_sep = sel(c"separatorItem");
                    let sel_add = sel(c"addItem:");
                    let sel_target = sel(c"setTarget:");
                    let sel_tag = sel(c"setTag:");
                    for entry in entries {
                        if entry.is_separator {
                            let sep = unsafe { msg_ptr(item_cls, sel_sep) };
                            if !sep.is_null() {
                                unsafe { msg_void_ptr(self.menu, sel_add, sep) };
                            }
                            continue;
                        }
                        let (Some(title), Some(key)) =
                            (CfStr::new(&entry.label), CfStr::new(entry.key_equivalent))
                        else {
                            continue;
                        };
                        let alloc = unsafe { msg_ptr(item_cls, sel_alloc) };
                        if alloc.is_null() {
                            continue;
                        }
                        let mi = unsafe {
                            msg_ptr_3(alloc, sel_init, title.as_ptr(), action_sel, key.as_ptr())
                        };
                        if mi.is_null() {
                            continue;
                        }
                        unsafe {
                            msg_void_ptr(mi, sel_target, self.target);
                            msg_void_isize(mi, sel_tag, entry.tag as isize);
                            msg_void_bool(mi, sel_enabled, entry.enabled);
                            msg_void_ptr(self.menu, sel_add, mi);
                            objc_release(mi);
                        }
                    }
                    self.menu_populated = true;
                }
            }
            let button = unsafe { msg_ptr(self.status_item, sel(c"button")) };
            if button.is_null() {
                return;
            }
            let img_cls = unsafe { objc_getClass(c"NSImage".as_ptr()) };
            let img = if !img_cls.is_null()
                && let Some(desc) = CfStr::new("Cloak")
            {
                let mut raw = if state.locked {
                    ptr::null_mut()
                } else {
                    unsafe { regents_crown_image(img_cls, state.door_running) }
                };
                if !raw.is_null() {
                    unsafe {
                        msg_void_ptr(raw, sel(c"setAccessibilityDescription:"), desc.as_ptr())
                    };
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
                    unsafe { msg_void_bool(raw, sel(c"setTemplate:"), true) };
                }
                raw
            } else {
                ptr::null_mut()
            };
            unsafe { msg_void_ptr(button, sel(c"setImage:"), img) };
            let (btn_title, img_pos) = if let Some(ref badge) = self.dev_badge {
                (
                    if img.is_null() {
                        format!("Cloak {badge}")
                    } else {
                        format!(" {badge}")
                    },
                    if img.is_null() {
                        NS_NO_IMAGE
                    } else {
                        NS_IMAGE_LEADING
                    },
                )
            } else if self.is_dev {
                (
                    if img.is_null() {
                        "Cloak DEV".into()
                    } else {
                        " DEV".into()
                    },
                    if img.is_null() {
                        NS_NO_IMAGE
                    } else {
                        NS_IMAGE_LEADING
                    },
                )
            } else if img.is_null() {
                ("Cloak".into(), NS_NO_IMAGE)
            } else {
                (String::new(), NS_IMAGE_ONLY)
            };
            if let Some(t) = CfStr::new(&btn_title) {
                unsafe { msg_void_ptr(button, sel(c"setTitle:"), t.as_ptr()) };
            }
            unsafe { msg_void_isize(button, sel(c"setImagePosition:"), img_pos) };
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
            if let Some(tip) = CfStr::new(&tooltip) {
                unsafe { msg_void_ptr(button, sel(c"setToolTip:"), tip.as_ptr()) };
            }
            self.last_state = Some(state.clone());
        }
    }

    /// Live macOS `NSStatusBar` / `NSStatusItem` handle backed by zero-dependency ObjC runtime FFI.
    pub struct MacOsNativeTray {
        inner: Mutex<Option<MacOsTrayInner>>,
        status: TrayStatus,
    }

    impl MacOsNativeTray {
        pub fn attach(config: NativeTrayConfig, callback: TrayEventCallback) -> Self {
            let unavailable = |reason: String| Self {
                inner: Mutex::new(None),
                status: TrayStatus::Unavailable { reason },
            };
            let _pool = PoolGuard::push();
            if !is_main_thread() {
                return unavailable("macOS menu bar item requires the main UI thread.".into());
            }
            if unsafe { NSApp }.is_null() {
                return unavailable("NSApplication is not initialized.".into());
            }
            let bar_cls = unsafe { objc_getClass(c"NSStatusBar".as_ptr()) };
            let menu_cls = unsafe { objc_getClass(c"NSMenu".as_ptr()) };
            let target_cls = ensure_tray_target_class();
            if bar_cls.is_null() || menu_cls.is_null() || target_cls.is_null() {
                return unavailable("AppKit status bar classes are unavailable.".into());
            }
            let bar = unsafe { msg_ptr(bar_cls, sel(c"systemStatusBar")) };
            if bar.is_null() {
                return unavailable("NSStatusBar.systemStatusBar returned null.".into());
            }
            let item = unsafe {
                msg_ptr_f64(
                    bar,
                    sel(c"statusItemWithLength:"),
                    NS_VARIABLE_STATUS_ITEM_LENGTH,
                )
            };
            if item.is_null() {
                return unavailable("macOS refused to allocate NSStatusItem.".into());
            }
            unsafe { objc_retain(item) };
            let menu = unsafe { alloc_init(menu_cls) };
            let target = unsafe { alloc_init(target_cls) };
            if menu.is_null() || target.is_null() {
                unsafe {
                    if !menu.is_null() {
                        objc_release(menu);
                    }
                    if !target.is_null() {
                        objc_release(target);
                    }
                    msg_void_ptr(bar, sel(c"removeStatusItem:"), item);
                    objc_release(item);
                }
                return unavailable("Failed to allocate NSMenu or tray target.".into());
            }
            let adapter = MacOsTrayAdapter {
                bundle_id: if config.bundle_id.trim().is_empty() {
                    super::MACOS_BUNDLE_ID_PROD.into()
                } else {
                    config.bundle_id.clone()
                },
                dev_letter: config.dev_letter,
                dock_visible: true,
                menu_bar_visible: true,
            };
            let autosave = adapter.status_item_autosave_name();
            if let Some(ns_auto) = CfStr::new(&autosave) {
                unsafe { msg_void_ptr(item, sel(c"setAutosaveName:"), ns_auto.as_ptr()) };
            }
            unsafe { msg_void_bool(menu, sel(c"setAutoenablesItems:"), false) };
            if let Ok(mut map) = tray_dispatch_map().lock() {
                map.insert(target as usize, callback);
            }
            let mut inner = MacOsTrayInner {
                status_item: item,
                menu,
                target,
                display_name: config.display_name,
                dev_badge: adapter.dev_badge_title(),
                is_dev: config.is_dev || adapter.dev_letter.is_some(),
                menu_populated: false,
                last_state: None,
            };
            unsafe {
                inner.apply_state(&config.initial_state);
                msg_void_ptr(inner.status_item, sel(c"setMenu:"), inner.menu);
                msg_void_bool(inner.status_item, sel(c"setVisible:"), true);
            }
            Self {
                inner: Mutex::new(Some(inner)),
                status: TrayStatus::Attached {
                    backend: TrayBackend::TrayIconNative,
                    detail: format!("macOS NSStatusItem ({autosave})"),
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
                // The retained NSStatusItem stays attached and keeps its menu while hidden.
                unsafe { msg_void_bool(inner.status_item, sel(c"setVisible:"), visible) };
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
            msg_void_ptr(inner.status_item, sel(c"setMenu:"), ptr::null());
            let bar_cls = objc_getClass(c"NSStatusBar".as_ptr());
            if !bar_cls.is_null() {
                let bar = msg_ptr(bar_cls, sel(c"systemStatusBar"));
                if !bar.is_null() {
                    msg_void_ptr(bar, sel(c"removeStatusItem:"), inner.status_item);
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
                let inner = unsafe { Box::from_raw(ctx.cast::<MacOsTrayInner>()) };
                release_tray_inner(*inner);
            }
        }));
    }

    impl Drop for MacOsNativeTray {
        fn drop(&mut self) {
            let taken = self.inner.lock().ok().and_then(|mut g| g.take());
            let Some(inner) = taken else {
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
                        (&raw const _dispatch_main_q).cast::<c_void>(),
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
    struct GlobalAuthBlock {
        _isa: *const c_void,
        _flags: c_int,
        _reserved: c_int,
        _invoke: unsafe extern "C" fn(*mut c_void, i8, *mut c_void),
        _descriptor: *const GlobalBlockDesc,
    }

    unsafe impl Sync for GlobalAuthBlock {}

    #[repr(C)]
    struct GlobalErrBlock {
        _isa: *const c_void,
        _flags: c_int,
        _reserved: c_int,
        _invoke: unsafe extern "C" fn(*mut c_void, *mut c_void),
        _descriptor: *const GlobalBlockDesc,
    }

    unsafe impl Sync for GlobalErrBlock {}

    unsafe extern "C" fn noop_auth_completion(_block: *mut c_void, _ok: i8, _err: *mut c_void) {}
    unsafe extern "C" fn noop_err_completion(_block: *mut c_void, _err: *mut c_void) {}

    #[cfg(target_arch = "aarch64")]
    const AUTH_BLOCK_SIG: &CStr = c"v20@?0B8@\"NSError\"12";
    #[cfg(not(target_arch = "aarch64"))]
    const AUTH_BLOCK_SIG: &CStr = c"v20@?0c8@\"NSError\"12";
    const ERR_BLOCK_SIG: &CStr = c"v16@?0@\"NSError\"8";

    static AUTH_DESC: GlobalBlockDesc = GlobalBlockDesc {
        _reserved: 0,
        _size: std::mem::size_of::<GlobalAuthBlock>() as c_ulong,
        _signature: AUTH_BLOCK_SIG.as_ptr(),
        _layout: ptr::null(),
    };
    static ERR_DESC: GlobalBlockDesc = GlobalBlockDesc {
        _reserved: 0,
        _size: std::mem::size_of::<GlobalErrBlock>() as c_ulong,
        _signature: ERR_BLOCK_SIG.as_ptr(),
        _layout: ptr::null(),
    };
    static AUTH_BLOCK: GlobalAuthBlock = GlobalAuthBlock {
        _isa: (&raw const _NSConcreteGlobalBlock).cast::<c_void>(),
        _flags: BLOCK_IS_GLOBAL | BLOCK_HAS_SIGNATURE,
        _reserved: 0,
        _invoke: noop_auth_completion,
        _descriptor: &raw const AUTH_DESC,
    };
    static ERR_BLOCK: GlobalErrBlock = GlobalErrBlock {
        _isa: (&raw const _NSConcreteGlobalBlock).cast::<c_void>(),
        _flags: BLOCK_IS_GLOBAL | BLOCK_HAS_SIGNATURE,
        _reserved: 0,
        _invoke: noop_err_completion,
        _descriptor: &raw const ERR_DESC,
    };
    static UN_AUTH_OPTIONS_REQUESTED: AtomicUsize = AtomicUsize::new(0);

    fn has_main_bundle_identifier() -> bool {
        let cls = unsafe { objc_getClass(c"NSBundle".as_ptr()) };
        if cls.is_null() {
            return false;
        }
        let bundle = unsafe { msg_ptr(cls, sel(c"mainBundle")) };
        if bundle.is_null() {
            return false;
        }
        let bid = unsafe { msg_ptr(bundle, sel(c"bundleIdentifier")) };
        if bid.is_null() || unsafe { msg_isize(bid, sel(c"length")) } <= 0 {
            return false;
        }
        let path = unsafe { msg_ptr(bundle, sel(c"bundlePath")) };
        if path.is_null() {
            return false;
        }
        let Some(suffix) = CfStr::new(".app") else {
            return false;
        };
        unsafe { has_suffix(path, sel(c"hasSuffix:"), suffix.as_ptr()) != 0 }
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

    // SMAppService belongs to the running application bundle. An unbundled
    // developer binary cannot register a different copy of Cloak at login.
    impl LoginItem {
        fn service_class() -> *mut c_void {
            static FRAMEWORK: OnceLock<bool> = OnceLock::new();
            let loaded = *FRAMEWORK.get_or_init(|| {
                let path =
                    c"/System/Library/Frameworks/ServiceManagement.framework/ServiceManagement";
                !unsafe { dlopen(path.as_ptr(), RTLD_LAZY | RTLD_LOCAL) }.is_null()
            });
            if !loaded || !has_main_bundle_identifier() {
                return ptr::null_mut();
            }
            unsafe { objc_getClass(c"SMAppService".as_ptr()) }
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
            if class.is_null() {
                return Self::Unavailable;
            }
            // mainAppService returns an autoreleased object. Both selectors
            // take an optional NSError**. Read back the effective OS state.
            let service = unsafe { msg_ptr(class, sel(c"mainAppService")) };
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
            match unsafe { msg_isize(service, sel(c"status")) } {
                // A fresh install may have no login item yet (notFound).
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
                unsafe { msg_void(class, sel(c"openSystemSettingsLoginItems")) };
            }
        }
    }

    objc_method!(fn request_authorization(options: usize, completion: *const GlobalAuthBlock));
    objc_method!(fn add_notification(request: *mut c_void, completion: *const GlobalErrBlock));

    fn try_post_user_notification(id: &str, title: &str, body: &str, play_sound: bool) -> bool {
        if !has_main_bundle_identifier() {
            return false;
        }
        static UN_FW: OnceLock<bool> = OnceLock::new();
        let loaded = *UN_FW.get_or_init(|| {
            let path = c"/System/Library/Frameworks/UserNotifications.framework/UserNotifications";
            !unsafe { dlopen(path.as_ptr(), RTLD_LAZY | RTLD_LOCAL) }.is_null()
        });
        if !loaded {
            return false;
        }
        let center_cls = unsafe { objc_getClass(c"UNUserNotificationCenter".as_ptr()) };
        let content_cls = unsafe { objc_getClass(c"UNMutableNotificationContent".as_ptr()) };
        let req_cls = unsafe { objc_getClass(c"UNNotificationRequest".as_ptr()) };
        if center_cls.is_null() || content_cls.is_null() || req_cls.is_null() {
            return false;
        }
        let center = unsafe { msg_ptr(center_cls, sel(c"currentNotificationCenter")) };
        if center.is_null() {
            return false;
        }
        let auth_opts = if play_sound {
            UN_AUTH_OPTION_ALERT | UN_AUTH_OPTION_SOUND
        } else {
            UN_AUTH_OPTION_ALERT
        };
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
        if content.is_null() {
            return false;
        }
        let (Some(ns_id), Some(ns_title), Some(ns_body)) =
            (CfStr::new(id), CfStr::new(title), CfStr::new(body))
        else {
            unsafe { objc_release(content) };
            return false;
        };
        let sound = if play_sound {
            let sound_cls = unsafe { objc_getClass(c"UNNotificationSound".as_ptr()) };
            if sound_cls.is_null() {
                ptr::null()
            } else {
                unsafe { msg_ptr(sound_cls, sel(c"defaultSound")) }.cast_const()
            }
        } else {
            ptr::null()
        };
        unsafe {
            msg_void_ptr(content, sel(c"setTitle:"), ns_title.as_ptr());
            msg_void_ptr(content, sel(c"setBody:"), ns_body.as_ptr());
            msg_void_ptr(content, sel(c"setSound:"), sound);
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
        // Unbundled binary fallback: pass title/body strictly via argv (zero shell/script interpolation).
        let display_line = if play_sound {
            "display notification (item 1 of argv) with title (item 2 of argv) \
             sound name \"default\""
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
pub use macos_native_shell::{LoginItem, MacOsNativeTray, control_accent_rgb};

#[cfg(target_os = "macos")]
pub(crate) fn post_macos_redacted_notification(
    id: &str,
    title: &str,
    body: &str,
    play_sound: bool,
) -> Result<(), PlatformError> {
    macos_native_shell::post_macos_redacted_notification(id, title, body, play_sound)
}
