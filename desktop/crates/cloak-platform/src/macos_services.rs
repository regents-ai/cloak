//! macOS Services (`NSApplication.servicesProvider`) for system-wide text selection actions:
//! - Ask Cloak Privately (`askCloakPrivately:userData:error:`)
//! - Scrub Secrets with Cloak (`scrubSecretsWithCloak:userData:error:`)
//! - Rewrite Privately with Cloak (`rewritePrivatelyWithCloak:userData:error:`)

use std::sync::Arc;

/// Text-selection action dispatched from the macOS Services menu into the GPUI desktop shell.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OsTextServiceRequest {
    AskPrivately { selected_text: String },
    RewritePrivately { selected_text: String },
}

/// Callback invoked synchronously by the in-place `Scrub Secrets with Cloak` macOS Service.
/// Returns `Ok((scrubbed_text, secret_count))` or an error string (preserving the caller's
/// original selection untouched when blocked, e.g. while Cloak is locked).
pub type ScrubTextFn = Arc<dyn Fn(&str) -> Result<(String, usize), &'static str> + Send + Sync>;

/// Callback invoked synchronously by `Ask Cloak Privately` and `Rewrite Privately with Cloak`
/// before reading or queuing selected text. Returning `Err(msg)` displays an actionable macOS
/// Services alert without queuing stale text.
pub type ServiceReadyFn = Arc<dyn Fn() -> Result<(), &'static str> + Send + Sync>;

/// Registers the OS text Services provider on the main application thread (macOS only; no-op
/// on Windows and Linux).
pub fn register_os_text_services(scrub_fn: ScrubTextFn, ready_fn: ServiceReadyFn) {
    #[cfg(target_os = "macos")]
    macos_impl::register(scrub_fn, ready_fn);
    #[cfg(not(target_os = "macos"))]
    let _ = (scrub_fn, ready_fn);
}

/// Discards any queued text-selection service requests so selections from before a lock or
/// restriction can never be delivered later.
pub fn clear_pending_os_text_service_requests() {
    #[cfg(target_os = "macos")]
    macos_impl::clear_pending();
}

/// Close pending automation requests and unregister the OS text Services provider.
pub fn shutdown_os_services() {
    #[cfg(target_os = "macos")]
    {
        crate::macos::automation::shutdown();
        macos_impl::shutdown();
    }
}

/// Awaits the next text-selection service request (`Ask Cloak Privately` or
/// `Rewrite Privately with Cloak`), returning `None` after shutdown or on non-macOS hosts.
pub async fn next_os_text_service_request() -> Option<OsTextServiceRequest> {
    #[cfg(target_os = "macos")]
    {
        macos_impl::next_request().await
    }
    #[cfg(not(target_os = "macos"))]
    {
        None
    }
}

#[cfg(target_os = "macos")]
mod macos_impl {
    use super::{OsTextServiceRequest, ScrubTextFn, ServiceReadyFn};
    use crate::macos::cf::CfStr;
    use crate::macos::objc::{
        PoolGuard, alloc_init, autoreleased_ns_string, cls, ns_string_to_rust, sel, send_ptr,
        send_ptr_ptr, send_void, send_void_ptr,
    };
    use crate::macos::{objc_method, objc_release};
    use std::collections::VecDeque;
    use std::ffi::{c_char, c_void};
    use std::ptr;
    use std::sync::{LazyLock, Mutex, OnceLock};
    use std::task::{Poll, Waker};

    const MAX_QUICK_BAR_SERVICE_CHARS: usize = 12_000;
    const MAX_SCRUB_SERVICE_BYTES: usize = 1_048_576;
    const MAX_QUEUED_REQUESTS: usize = 16;

    #[link(name = "AppKit", kind = "framework")]
    unsafe extern "C" {
        static NSApp: *mut c_void;
        fn NSUpdateDynamicServices();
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
    }

    objc_method!(fn msg_i8_ptr_ptr(a: *const c_void, b: *const c_void) -> i8);

    #[derive(Default)]
    struct ServiceState {
        pending: VecDeque<OsTextServiceRequest>,
        waker: Option<Waker>,
        scrub_fn: Option<ScrubTextFn>,
        ready_fn: Option<ServiceReadyFn>,
        provider_obj: usize,
        closed: bool,
    }

    static STATE: LazyLock<Mutex<ServiceState>> = LazyLock::new(Mutex::default);

    unsafe fn set_service_error(error_out: *mut *mut c_void, msg: &str) {
        if error_out.is_null() {
            return;
        }
        let ns_err = unsafe { autoreleased_ns_string(msg) };
        if !ns_err.is_null() {
            unsafe { *error_out = ns_err };
        }
    }

    unsafe fn read_pasteboard_raw(pboard: *mut c_void) -> Option<String> {
        if pboard.is_null() {
            return None;
        }
        for ptype in ["public.utf8-plain-text", "NSStringPboardType"] {
            let Some(type_cf) = CfStr::new(ptype) else {
                continue;
            };
            let ns_str = unsafe { send_ptr_ptr(pboard, c"stringForType:", type_cf.as_ptr()) };
            if let Some(text) = unsafe { ns_string_to_rust(ns_str) } {
                return Some(text);
            }
        }
        None
    }

    unsafe fn write_pasteboard_string(pboard: *mut c_void, value: &str) -> bool {
        if pboard.is_null() {
            return false;
        }
        let Some(text_cf) = CfStr::new(value) else {
            return false;
        };
        let Some(type_cf) = CfStr::new("public.utf8-plain-text") else {
            return false;
        };
        unsafe {
            send_void(pboard, c"clearContents");
            msg_i8_ptr_ptr(
                pboard,
                sel(c"setString:forType:"),
                text_cf.as_ptr(),
                type_cf.as_ptr(),
            ) != 0
        }
    }

    fn read_capped_selection(pboard: *mut c_void) -> Option<String> {
        let raw = unsafe { read_pasteboard_raw(pboard) }?;
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return None;
        }
        Some(trimmed.chars().take(MAX_QUICK_BAR_SERVICE_CHARS).collect())
    }

    fn enqueue_request(req: OsTextServiceRequest) {
        let Ok(mut st) = STATE.lock() else {
            return;
        };
        if st.closed {
            return;
        }
        if st.pending.len() >= MAX_QUEUED_REQUESTS {
            st.pending.pop_front();
        }
        st.pending.push_back(req);
        let waker = st.waker.take();
        drop(st);
        if let Some(w) = waker {
            w.wake();
        }
    }

    pub(super) fn clear_pending() {
        if let Ok(mut st) = STATE.lock() {
            st.pending.clear();
        }
    }

    fn run_prompt_service(
        pboard: *mut c_void,
        build_req: fn(String) -> OsTextServiceRequest,
    ) -> Option<&'static str> {
        let ready_fn = STATE.lock().ok().and_then(|st| st.ready_fn.clone());
        let Some(ready_fn) = ready_fn else {
            return Some("Cloak is not ready to accept text yet.");
        };
        if let Err(msg) = ready_fn() {
            clear_pending();
            return Some(msg);
        }
        let Some(selected) = read_capped_selection(pboard) else {
            return Some("No text selected for Cloak.");
        };
        enqueue_request(build_req(selected));
        None
    }

    fn run_scrub_service(pboard: *mut c_void) -> Option<&'static str> {
        let Some(raw) = (unsafe { read_pasteboard_raw(pboard) }) else {
            return Some("No text selected for Cloak.");
        };
        if raw.trim().is_empty() {
            return Some("No text selected for Cloak.");
        }
        if raw.len() > MAX_SCRUB_SERVICE_BYTES {
            return Some("Selected text exceeds Cloak's 1 MiB service scrubbing limit.");
        }
        let scrub_fn = STATE.lock().ok().and_then(|st| st.scrub_fn.clone());
        let Some(scrub_fn) = scrub_fn else {
            return Some("Cloak secret scrubbing is not ready.");
        };
        let (scrubbed, count) = match scrub_fn(&raw) {
            Ok(res) => res,
            Err(msg) => {
                clear_pending();
                return Some(msg);
            }
        };
        if !unsafe { write_pasteboard_string(pboard, &scrubbed) } {
            return Some("Cloak could not write scrubbed text back.");
        }
        if count > 0 {
            let pb_cls = cls(c"NSPasteboard");
            if !pb_cls.is_null() {
                let general = unsafe { send_ptr(pb_cls, c"generalPasteboard") };
                let _ = unsafe { write_pasteboard_string(general, &scrubbed) };
            }
        }
        None
    }

    unsafe extern "C" fn on_ask_cloak_privately(
        _this: *mut c_void,
        _cmd: *mut c_void,
        pboard: *mut c_void,
        _user_data: *mut c_void,
        error_out: *mut *mut c_void,
    ) {
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            // Drain temporary ObjC objects in an inner pool BEFORE allocating `*error_out`,
            // so the returned error `NSString *` lives in AppKit's caller autorelease pool.
            let err_msg = {
                let _pool = PoolGuard::push();
                run_prompt_service(pboard, |selected_text| OsTextServiceRequest::AskPrivately {
                    selected_text,
                })
            };
            if let Some(msg) = err_msg {
                unsafe { set_service_error(error_out, msg) };
            }
        }));
    }

    unsafe extern "C" fn on_rewrite_privately(
        _this: *mut c_void,
        _cmd: *mut c_void,
        pboard: *mut c_void,
        _user_data: *mut c_void,
        error_out: *mut *mut c_void,
    ) {
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let err_msg = {
                let _pool = PoolGuard::push();
                run_prompt_service(pboard, |selected_text| {
                    OsTextServiceRequest::RewritePrivately { selected_text }
                })
            };
            if let Some(msg) = err_msg {
                unsafe { set_service_error(error_out, msg) };
            }
        }));
    }

    unsafe extern "C" fn on_scrub_secrets(
        _this: *mut c_void,
        _cmd: *mut c_void,
        pboard: *mut c_void,
        _user_data: *mut c_void,
        error_out: *mut *mut c_void,
    ) {
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let err_msg = {
                let _pool = PoolGuard::push();
                run_scrub_service(pboard)
            };
            if let Some(msg) = err_msg {
                unsafe { set_service_error(error_out, msg) };
            }
        }));
    }

    fn ensure_services_provider_class() -> *mut c_void {
        static CLS: OnceLock<usize> = OnceLock::new();
        *CLS.get_or_init(|| {
            let name = c"CloakNativeServicesProvider";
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
            let methods: [(&std::ffi::CStr, *const c_void); 3] = [
                (
                    c"askCloakPrivately:userData:error:",
                    on_ask_cloak_privately as *const () as *const c_void,
                ),
                (
                    c"scrubSecretsWithCloak:userData:error:",
                    on_scrub_secrets as *const () as *const c_void,
                ),
                (
                    c"rewritePrivatelyWithCloak:userData:error:",
                    on_rewrite_privately as *const () as *const c_void,
                ),
            ];
            for (selector, imp) in methods {
                if unsafe { class_addMethod(c, sel(selector), imp, c"v@:@@^@".as_ptr()) } == 0 {
                    unsafe { objc_disposeClassPair(c) };
                    return 0;
                }
            }
            unsafe { objc_registerClassPair(c) };
            c as usize
        }) as *mut c_void
    }

    pub(super) fn register(scrub_fn: ScrubTextFn, ready_fn: ServiceReadyFn) {
        let _pool = PoolGuard::push();
        let Ok(mut st) = STATE.lock() else {
            return;
        };
        st.closed = false;
        st.scrub_fn = Some(scrub_fn);
        st.ready_fn = Some(ready_fn);
        if st.provider_obj == 0 {
            let provider_cls = ensure_services_provider_class();
            if !provider_cls.is_null() {
                let provider = unsafe { alloc_init(provider_cls) };
                if !provider.is_null() {
                    st.provider_obj = provider as usize;
                }
            }
        }
        let provider_ptr = st.provider_obj as *mut c_void;
        drop(st);

        if !provider_ptr.is_null() && !unsafe { NSApp }.is_null() {
            unsafe {
                send_void_ptr(NSApp, c"setServicesProvider:", provider_ptr);
                NSUpdateDynamicServices();
            }
        }
    }

    pub(super) fn shutdown() {
        let _pool = PoolGuard::push();
        let (provider_ptr, waker) = match STATE.lock() {
            Ok(mut st) => {
                st.closed = true;
                st.pending.clear();
                st.scrub_fn = None;
                st.ready_fn = None;
                let ptr = st.provider_obj as *mut c_void;
                st.provider_obj = 0;
                (ptr, st.waker.take())
            }
            Err(_) => return,
        };
        if !unsafe { NSApp }.is_null() {
            unsafe { send_void_ptr(NSApp, c"setServicesProvider:", ptr::null()) };
        }
        if !provider_ptr.is_null() {
            unsafe { objc_release(provider_ptr) };
        }
        if let Some(w) = waker {
            w.wake();
        }
    }

    pub(super) async fn next_request() -> Option<OsTextServiceRequest> {
        std::future::poll_fn(|cx| {
            let Ok(mut st) = STATE.lock() else {
                return Poll::Ready(None);
            };
            if let Some(req) = st.pending.pop_front() {
                return Poll::Ready(Some(req));
            }
            if st.closed {
                return Poll::Ready(None);
            }
            st.waker = Some(cx.waker().clone());
            Poll::Pending
        })
        .await
    }
}
