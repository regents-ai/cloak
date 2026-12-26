//! Native macOS AppleScript (`NSScriptCommand`) bridge for the 7 commands in `app/RegentsCloak.sdef`.
//!
//! Dynamically registers the 7 `NSScriptCommand` subclasses on the main thread before the first
//! Apple event arrives and bridges each invocation into `macos::automation` with exact-once
//! main-thread retain/resume/release semantics.

use super::automation::{self, Reply};
use super::objc::{PoolGuard, cls, sel, send_bool, send_void, send_void_ptr, set_cf_str};
use super::{MACOS_APPLESCRIPT_COMMANDS, MacOsAutomationBridge, objc_release};
use crate::PlatformAutomationAction;
use std::ffi::{CStr, CString, c_char, c_void};
use std::ptr;
use std::sync::Mutex;
use std::sync::atomic::{AtomicPtr, Ordering};

/// Apple Event error code (`CarbonCore/MacErrors.h`: `errAEEventFailed = -10000`).
const ERR_AE_EVENT_FAILED: isize = -10000;
const INVALID_ACTION: &str = "Invalid Cloak action.";
const UNAVAILABLE: &str = "Cloak is unavailable. Try again.";

#[link(name = "Foundation", kind = "framework")]
unsafe extern "C" {
    // Anchors a direct Mach-O symbol reference into `Foundation.framework` so
    // `NSScriptCommand` is linked and loaded before dynamic subclass registration.
    #[link_name = "OBJC_CLASS_$_NSScriptCommand"]
    static OBJC_CLASS_NS_SCRIPT_COMMAND: c_void;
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
    fn object_getClassName(obj: *mut c_void) -> *const c_char;
    fn objc_retain(obj: *mut c_void) -> *mut c_void;
}

unsafe extern "C" {
    fn dispatch_async_f(
        queue: *const c_void,
        context: *mut c_void,
        work: unsafe extern "C" fn(*mut c_void),
    );
    static _dispatch_main_q: [usize; 16];
}

objc_method!(fn msg_void_isize(val: isize));

static REGISTERED: Mutex<bool> = Mutex::new(false);

fn is_main_thread() -> bool {
    let thread_cls = cls(c"NSThread");
    // SAFETY: `NSThread` responds to class method `+isMainThread` returning `BOOL`.
    !thread_cls.is_null() && unsafe { send_bool(thread_cls, c"isMainThread") }
}

fn resolve_applescript_action(class_name: &str) -> Option<PlatformAutomationAction> {
    let spec = MACOS_APPLESCRIPT_COMMANDS
        .iter()
        .find(|spec| spec.cocoa_class == class_name)?;
    MacOsAutomationBridge::map_applescript(spec.command_name).ok()
}

fn refusal_reason(result: Reply) -> Option<&'static str> {
    match result {
        Reply::Done | Reply::Bool(_) | Reply::Text(_) => None,
        Reply::Refused(reason) => Some(reason),
    }
}

/// # Safety
/// `command` must be a valid `NSScriptCommand *` owned by the current execution or
/// resumed exclusively on the main thread.
unsafe fn set_script_error(command: *mut c_void, reason: &str) {
    // SAFETY: `NSScriptCommand` exposes `-setScriptErrorNumber:(NSInteger)` and
    // `@property (nullable, copy) NSString *scriptErrorString`.
    unsafe {
        msg_void_isize(command, sel(c"setScriptErrorNumber:"), ERR_AE_EVENT_FAILED);
        set_cf_str(command, c"setScriptErrorString:", reason);
    }
}

/// # Safety
/// Must run on the main thread with sole ownership of one `+1` retained, suspended
/// `NSScriptCommand *` that has not yet been resumed.
unsafe fn finish_script_command(command: *mut c_void, error: Option<&'static str>) {
    let _pool = PoolGuard::push();
    if command.is_null() {
        return;
    }
    if let Some(reason) = error {
        unsafe { set_script_error(command, reason) };
    }
    // SAFETY: Matches `-[NSScriptCommand resumeExecutionWithResult:(nullable id)]` and
    // balances the single `objc_retain` taken before enqueueing.
    unsafe {
        send_void_ptr(command, c"resumeExecutionWithResult:", ptr::null());
        objc_release(command);
    }
}

struct MainResumeTask {
    command: *mut c_void,
    error: Option<&'static str>,
}

unsafe extern "C" fn resume_script_command_on_main(ctx: *mut c_void) {
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        if ctx.is_null() {
            return;
        }
        // SAFETY: `ctx` was allocated via `Box::into_raw` in `dispatch_resume_on_main`
        // and dispatched exactly once onto `_dispatch_main_q`.
        let task = unsafe { Box::from_raw(ctx.cast::<MainResumeTask>()) };
        // SAFETY: Running on the main dispatch queue with sole ownership of the
        // retained suspended `NSScriptCommand`.
        unsafe { finish_script_command(task.command, task.error) };
    }));
}

fn dispatch_resume_on_main(command: *mut c_void, error: Option<&'static str>) {
    let raw = Box::into_raw(Box::new(MainResumeTask { command, error })).cast::<c_void>();
    // SAFETY: `_dispatch_main_q` is the process main GCD queue; ownership of `raw`
    // transfers to `resume_script_command_on_main`.
    unsafe {
        dispatch_async_f(
            (&raw const _dispatch_main_q).cast(),
            raw,
            resume_script_command_on_main,
        );
    }
}

fn resume_on_main(command: *mut c_void, error: Option<&'static str>) {
    if is_main_thread() {
        // SAFETY: Already executing on the main thread with sole ownership of the
        // retained suspended `NSScriptCommand`.
        unsafe { finish_script_command(command, error) };
    } else {
        dispatch_resume_on_main(command, error);
    }
}

/// Single-shot handle owning one `+1` retain on a suspended `NSScriptCommand`.
/// Guarantees exactly one main-thread resume + release across success, refusal,
/// timeout, shutdown, or unexpected drop.
pub(super) struct ScriptReply {
    command: AtomicPtr<c_void>,
}

impl ScriptReply {
    fn new(retained_command: *mut c_void) -> Self {
        Self {
            command: AtomicPtr::new(retained_command),
        }
    }

    pub(super) fn complete(self, result: Reply) {
        let cmd = self.command.swap(ptr::null_mut(), Ordering::AcqRel);
        if !cmd.is_null() {
            resume_on_main(cmd, refusal_reason(result));
        }
    }

    pub(super) fn complete_async_on_main(self, result: Reply) {
        let cmd = self.command.swap(ptr::null_mut(), Ordering::AcqRel);
        if !cmd.is_null() {
            dispatch_resume_on_main(cmd, refusal_reason(result));
        }
    }
}

impl Drop for ScriptReply {
    fn drop(&mut self) {
        let cmd = self.command.swap(ptr::null_mut(), Ordering::AcqRel);
        if !cmd.is_null() {
            resume_on_main(cmd, Some(UNAVAILABLE));
        }
    }
}

unsafe extern "C" fn perform_default_implementation(
    this: *mut c_void,
    _cmd: *mut c_void,
) -> *mut c_void {
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _pool = PoolGuard::push();
        if this.is_null() {
            return;
        }
        // SAFETY: `this` is a live `NSScriptCommand` instance provided by Cocoa Scripting.
        let class_ptr = unsafe { object_getClassName(this) };
        let class_name = (!class_ptr.is_null())
            .then(|| unsafe { CStr::from_ptr(class_ptr) }.to_str().ok())
            .flatten();
        let Some(action) = class_name.and_then(resolve_applescript_action) else {
            unsafe { set_script_error(this, INVALID_ACTION) };
            return;
        };
        if !is_main_thread() || !automation::can_accept_request() {
            unsafe { set_script_error(this, UNAVAILABLE) };
            return;
        }
        // Suspend execution and retain `this` on the main thread before enqueueing so
        // completion/timeout can never race ahead of `suspendExecution` or release early.
        // SAFETY: Executing on the main thread inside `performDefaultImplementation`.
        let retained = unsafe {
            send_void(this, c"suspendExecution");
            objc_retain(this)
        };
        if retained.is_null() {
            unsafe {
                set_script_error(this, UNAVAILABLE);
                send_void_ptr(this, c"resumeExecutionWithResult:", ptr::null());
            }
            return;
        }
        automation::enqueue_applescript(action, ScriptReply::new(retained));
    }));
    ptr::null_mut()
}

/// Registers the 7 `NSScriptCommand` subclasses from `app/RegentsCloak.sdef` on the main thread.
/// Must be called on the main thread before `NSApplication` processes its first Apple event.
/// Idempotent; returns `false` if called off the main thread or if `NSScriptCommand` is unavailable.
pub(super) fn register_applescript_commands() -> bool {
    if !is_main_thread() {
        return false;
    }
    let mut registered = REGISTERED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if *registered {
        return true;
    }
    let _pool = PoolGuard::push();
    // SAFETY: Taking the raw address of an exported Mach-O class symbol never
    // dereferences it and keeps `Foundation.framework` linked into the binary.
    std::hint::black_box(&raw const OBJC_CLASS_NS_SCRIPT_COMMAND);
    let superclass = cls(c"NSScriptCommand");
    if superclass.is_null() {
        return false;
    }
    let selector = sel(c"performDefaultImplementation");
    let imp = perform_default_implementation as *const () as *const c_void;
    for spec in MACOS_APPLESCRIPT_COMMANDS {
        let Ok(name) = CString::new(spec.cocoa_class) else {
            return false;
        };
        // SAFETY: Valid NUL-terminated class name; checking for an existing registration
        // keeps registration idempotent across retries or partial state.
        if !unsafe { objc_lookUpClass(name.as_ptr()) }.is_null() {
            continue;
        }
        // SAFETY: `superclass` is `NSScriptCommand` (`0` extra ivars); we attach
        // `- (nullable id)performDefaultImplementation` (`@@:`) before registering.
        let pair = unsafe { objc_allocateClassPair(superclass, name.as_ptr(), 0) };
        if pair.is_null() {
            return false;
        }
        if unsafe { class_addMethod(pair, selector, imp, c"@@:".as_ptr()) } == 0 {
            unsafe { objc_disposeClassPair(pair) };
            return false;
        }
        unsafe { objc_registerClassPair(pair) };
    }
    *registered = true;
    true
}
