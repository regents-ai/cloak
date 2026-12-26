//! Two-way macOS Widget & Control Center bridge matching `app/Sources/CloakWidgetBridge/WidgetBridge.swift`.
//!
//! Shares privacy-safe operational status and control commands through App Group
//! `367G3Z7G3J.sh.regents.cloak` (`NSUserDefaults` suite) and Darwin notification
//! `sh.regents.cloak.widgetCommand`. Never carries prompts, keys, or wallet addresses.

use std::collections::VecDeque;
use std::sync::{LazyLock, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

/// Shared App Group identifier matching `CloakWidgets.appex` and `WidgetBridge.swift`.
pub const MACOS_WIDGET_APP_GROUP: &str = "367G3Z7G3J.sh.regents.cloak";
/// Darwin notification posted by `CloakWidgets.appex` when a widget or Control Center action runs.
pub const MACOS_WIDGET_DARWIN_NOTIFICATION: &str = "sh.regents.cloak.widgetCommand";
/// Seconds between Unix epoch (`1970-01-01`) and Apple Foundation `Date` epoch (`2001-01-01`).
const APPLE_REFERENCE_DATE_UNIX_OFFSET: f64 = 978_307_200.0;

/// Privacy-safe operational snapshot wire-compatible with `WidgetSnapshot` in `WidgetBridge.swift`.
#[derive(Debug, Clone, PartialEq)]
pub struct WidgetSnapshotPayload {
    pub phase_raw: String,
    pub phase_title: String,
    pub start_step_title: Option<String>,
    pub cover_enabled: bool,
    pub active_mode: String,
    pub local_ready: bool,
    pub anon_v_expiry_days: Option<i64>,
    pub serving_active: Option<bool>,
    pub serving_model: Option<String>,
    pub serving_tps: Option<f64>,
    pub serving_requests: Option<i64>,
}

/// Control command emitted by `CloakWidgets.appex` widgets or Control Center controls.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WidgetCommandKind {
    Start,
    Pause,
    ToggleTor,
    EnableCover,
    DisableCover,
    ToggleCover,
    NewChat,
    NewLocalChat,
    NewNearChat,
    NewTokenChat,
    NewAnonChat,
    OpenFunds,
    OpenTour,
    OpenSettings,
    OpenServing,
}

impl WidgetCommandKind {
    pub fn from_raw(raw: &str) -> Option<Self> {
        match raw.trim() {
            "start" => Some(Self::Start),
            "pause" => Some(Self::Pause),
            "toggleTor" => Some(Self::ToggleTor),
            "enableCover" => Some(Self::EnableCover),
            "disableCover" => Some(Self::DisableCover),
            "toggleCover" => Some(Self::ToggleCover),
            "newChat" => Some(Self::NewChat),
            "newLocalChat" => Some(Self::NewLocalChat),
            "newNearChat" => Some(Self::NewNearChat),
            "newTokenChat" => Some(Self::NewTokenChat),
            "newAnonChat" => Some(Self::NewAnonChat),
            "openFunds" => Some(Self::OpenFunds),
            "openTour" => Some(Self::OpenTour),
            "openSettings" => Some(Self::OpenSettings),
            "openServing" => Some(Self::OpenServing),
            _ => None,
        }
    }

    pub const fn requires_url_confirmation(self) -> bool {
        matches!(
            self,
            Self::Start
                | Self::Pause
                | Self::ToggleTor
                | Self::EnableCover
                | Self::DisableCover
                | Self::ToggleCover
        )
    }
}

/// Dispatched widget or Control Center command with optional UUID for duplicate suppression.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DispatchedWidgetCommand {
    pub id: Option<String>,
    pub command: WidgetCommandKind,
}

static CLAIMED_COMMAND_IDS: LazyLock<Mutex<VecDeque<String>>> =
    LazyLock::new(|| Mutex::new(VecDeque::with_capacity(64)));

/// Claims a widget command ID so duplicate Darwin + URL deliveries execute at most once.
pub fn claim_widget_command_id(id: Option<&str>) -> bool {
    let Some(id) = id.map(str::trim).filter(|s| !s.is_empty()) else {
        return true;
    };
    let Ok(mut ring) = CLAIMED_COMMAND_IDS.lock() else {
        return true;
    };
    if ring.iter().any(|seen| seen == id) {
        return false;
    }
    if ring.len() >= 64 {
        ring.pop_front();
    }
    ring.push_back(id.to_owned());
    true
}

fn now_apple_reference_secs() -> f64 {
    let unix = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64());
    unix - APPLE_REFERENCE_DATE_UNIX_OFFSET
}

fn json_escape(input: &str) -> String {
    let mut out = String::with_capacity(input.len() + 2);
    out.push('"');
    for ch in input.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() => {
                use std::fmt::Write as _;
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Encodes `WidgetSnapshotPayload` into the exact JSON schema decoded by `WidgetBridge.swift`
/// (including Swift `JSONDecoder` default `Date` encoding = seconds since 2001-01-01 UTC).
pub fn encode_widget_snapshot_json(snapshot: &WidgetSnapshotPayload) -> Vec<u8> {
    use std::fmt::Write as _;
    let mut out = String::with_capacity(320);
    out.push('{');
    let _ = write!(
        out,
        "\"phaseRaw\":{},\"phaseTitle\":{},\"coverEnabled\":{},\"activeMode\":{},\"localReady\":{}",
        json_escape(&snapshot.phase_raw),
        json_escape(&snapshot.phase_title),
        snapshot.cover_enabled,
        json_escape(&snapshot.active_mode),
        snapshot.local_ready,
    );
    if let Some(ref step) = snapshot.start_step_title {
        let _ = write!(out, ",\"startStepTitle\":{}", json_escape(step));
    }
    if let Some(days) = snapshot.anon_v_expiry_days {
        let _ = write!(out, ",\"anonVExpiryDays\":{days}");
    }
    if let Some(active) = snapshot.serving_active {
        let _ = write!(out, ",\"servingActive\":{active}");
    }
    if let Some(ref model) = snapshot.serving_model {
        let _ = write!(out, ",\"servingModel\":{}", json_escape(model));
    }
    if let Some(tps) = snapshot.serving_tps.filter(|v| v.is_finite()) {
        let _ = write!(out, ",\"servingTPS\":{tps:.2}");
    }
    if let Some(reqs) = snapshot.serving_requests {
        let _ = write!(out, ",\"servingRequests\":{reqs}");
    }
    let updated_at = now_apple_reference_secs();
    let _ = write!(out, ",\"updatedAt\":{updated_at:.3}}}");
    out.into_bytes()
}

#[cfg(target_os = "macos")]
fn extract_json_string_field(raw: &str, key: &str) -> Option<String> {
    let needle = format!("\"{key}\"");
    let start = raw.find(&needle)? + needle.len();
    let rest = raw[start..].trim_start().strip_prefix(':')?.trim_start();
    let mut chars = rest.chars();
    if chars.next()? != '"' {
        return None;
    }
    let mut out = String::new();
    let mut escaped = false;
    for ch in chars {
        if escaped {
            match ch {
                '"' => out.push('"'),
                '\\' => out.push('\\'),
                'n' => out.push('\n'),
                'r' => out.push('\r'),
                't' => out.push('\t'),
                other => out.push(other),
            }
            escaped = false;
        } else if ch == '\\' {
            escaped = true;
        } else if ch == '"' {
            return Some(out);
        } else {
            out.push(ch);
        }
    }
    None
}

#[cfg(target_os = "macos")]
fn extract_json_f64_field(raw: &str, key: &str) -> Option<f64> {
    let needle = format!("\"{key}\"");
    let start = raw.find(&needle)? + needle.len();
    let rest = raw[start..].trim_start().strip_prefix(':')?.trim_start();
    let end = rest
        .find(|c: char| !matches!(c, '0'..='9' | '-' | '+' | '.' | 'e' | 'E'))
        .unwrap_or(rest.len());
    rest[..end].parse::<f64>().ok().filter(|v| v.is_finite())
}

#[cfg(target_os = "macos")]
fn decode_pending_command_json(bytes: &[u8], max_age_secs: f64) -> Option<DispatchedWidgetCommand> {
    let text = std::str::from_utf8(bytes).ok()?;
    let cmd_raw = extract_json_string_field(text, "command")?;
    let command = WidgetCommandKind::from_raw(&cmd_raw)?;
    let id = extract_json_string_field(text, "id");
    if let Some(created_at) = extract_json_f64_field(text, "createdAt") {
        let age = now_apple_reference_secs() - created_at;
        if age > max_age_secs || age < -60.0 {
            return None;
        }
    }
    Some(DispatchedWidgetCommand { id, command })
}

#[cfg(target_os = "macos")]
fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn extract_query_param<'a>(query: &'a str, key: &str) -> Option<&'a str> {
    for pair in query.split('&') {
        if let Some((k, v)) = pair.split_once('=')
            && k == key
        {
            return Some(v);
        }
    }
    None
}

/// Defense-in-depth gate ensuring dev builds (such as Cloak Dev R), debug builds, and
/// non-production bundles never read from or write to the live production App Group.
fn allow_live_app_group(is_dev: bool) -> bool {
    if is_dev || cfg!(debug_assertions) {
        return false;
    }
    if std::env::var("CLOAK_DEV").as_deref() == Ok("1") {
        return false;
    }
    if std::env::var("CLOAK_CHANNEL")
        .ok()
        .is_some_and(|ch| ch.trim().eq_ignore_ascii_case("dev"))
    {
        return false;
    }
    #[cfg(target_os = "macos")]
    {
        macos_impl::is_prod_main_bundle()
    }
    #[cfg(not(target_os = "macos"))]
    {
        false
    }
}

/// Ensures the App Group URL authentication token exists so `CloakWidgets.appex` can sign
/// `cloak://action/<cmd>?t=<token>&id=<uuid>` URLs.
pub fn ensure_widget_url_token(is_dev: bool) {
    #[cfg(target_os = "macos")]
    if allow_live_app_group(is_dev) {
        let _ = macos_impl::ensure_url_token();
    }
    #[cfg(not(target_os = "macos"))]
    let _ = is_dev;
}

/// Writes the live operational `WidgetSnapshotPayload` to the shared macOS App Group defaults
/// (strictly skipped for dev builds so Cloak Dev never overwrites production widgets).
pub fn write_widget_snapshot(is_dev: bool, snapshot: &WidgetSnapshotPayload) {
    if !allow_live_app_group(is_dev) {
        return;
    }
    #[cfg(target_os = "macos")]
    {
        let bytes = encode_widget_snapshot_json(snapshot);
        macos_impl::write_snapshot_bytes(&bytes);
    }
    #[cfg(not(target_os = "macos"))]
    let _ = snapshot;
}

/// Reads and removes any pending widget/Control Center command written by `CloakWidgets.appex`.
pub fn take_pending_widget_command(
    is_dev: bool,
    max_age_secs: f64,
) -> Option<DispatchedWidgetCommand> {
    if !allow_live_app_group(is_dev) {
        return None;
    }
    #[cfg(target_os = "macos")]
    {
        let raw = macos_impl::take_pending_command_bytes()?;
        decode_pending_command_json(&raw, max_age_secs)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = max_age_secs;
        None
    }
}

/// Parses a `cloak://action/<cmd>?t=<token>&id=<uuid>` deep link and validates its shared App
/// Group token in constant time. Returns `None` if `raw_url` is not a widget action URL.
pub fn parse_authenticated_widget_action_url(
    raw_url: &str,
    is_dev: bool,
) -> Option<(DispatchedWidgetCommand, bool)> {
    let trimmed = raw_url.trim();
    if trimmed.is_empty()
        || trimmed.len() > crate::MAX_DEEP_LINK_BYTES
        || trimmed.chars().any(char::is_control)
    {
        return None;
    }
    let (_, rest) = crate::split_cloak_url_scheme(trimmed)?;
    let (path_part, query_part) = rest.split_once('?').unwrap_or((rest, ""));
    let query = query_part.split('#').next().unwrap_or("");
    let mut segs = path_part.split('/').filter(|s| !s.is_empty());
    if !segs.next()?.eq_ignore_ascii_case("action") {
        return None;
    }
    let cmd_raw = segs.next()?;
    let command = WidgetCommandKind::from_raw(cmd_raw)?;
    let id = extract_query_param(query, "id")
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    #[cfg(target_os = "macos")]
    let token_valid = allow_live_app_group(is_dev)
        && match (
            macos_impl::read_url_token(),
            extract_query_param(query, "t"),
        ) {
            (Some(expected), Some(got)) if expected.len() >= 32 => {
                constant_time_eq(expected.as_bytes(), got.as_bytes())
            }
            _ => false,
        };
    #[cfg(not(target_os = "macos"))]
    let token_valid = {
        let _ = is_dev;
        false
    };
    Some((DispatchedWidgetCommand { id, command }, token_valid))
}

/// Registers the macOS Darwin notification observer for `sh.regents.cloak.widgetCommand`.
pub fn register_widget_command_observer(is_dev: bool) {
    #[cfg(target_os = "macos")]
    if allow_live_app_group(is_dev) {
        macos_impl::register_observer();
    }
    #[cfg(not(target_os = "macos"))]
    let _ = is_dev;
}

/// Unregisters the macOS Darwin notification observer and wakes any waiting task.
pub fn shutdown_widget_command_observer() {
    #[cfg(target_os = "macos")]
    macos_impl::shutdown_observer();
}

/// Awaits the next Darwin notification wakeup from `CloakWidgets.appex`.
/// Returns `false` once shut down or on non-macOS hosts.
pub async fn next_widget_command_wakeup() -> bool {
    #[cfg(target_os = "macos")]
    {
        macos_impl::next_wakeup().await
    }
    #[cfg(not(target_os = "macos"))]
    {
        false
    }
}

/// Requests macOS WidgetKit (`WidgetCenter` and, on macOS 26+, `ControlCenter`) to reload
/// Cloak's desktop widgets and Control Center controls.
pub fn reload_os_widgets_and_controls(is_dev: bool) {
    #[cfg(target_os = "macos")]
    if allow_live_app_group(is_dev) {
        macos_impl::reload_widgets();
    }
    #[cfg(not(target_os = "macos"))]
    let _ = is_dev;
}

#[cfg(target_os = "macos")]
mod macos_impl {
    use super::{MACOS_WIDGET_APP_GROUP, MACOS_WIDGET_DARWIN_NOTIFICATION};
    use crate::macos::cf::CfStr;
    use crate::macos::objc::{
        PoolGuard, cls, ns_string_to_rust, sel, send_ptr, send_ptr_ptr, send_usize, send_void,
        send_void_ptr,
    };
    use crate::macos::{objc_method, objc_release};
    use std::ffi::c_void;
    use std::path::Path;
    use std::ptr;
    use std::sync::{LazyLock, Mutex, OnceLock};
    use std::task::{Poll, Waker};
    use std::time::{SystemTime, UNIX_EPOCH};

    const PROD_BUNDLE_ID: &str = "sh.regents.cloak";
    const SNAPSHOT_KEY: &str = "cloak.widget.snapshot.v1";
    const COMMAND_KEY: &str = "cloak.widget.command.v1";
    const URL_TOKEN_KEY: &str = "cloak.widget.urlToken.v1";
    const CF_NOTIFICATION_DELIVER_IMMEDIATELY: isize = 4;

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFNotificationCenterGetDarwinNotifyCenter() -> *mut c_void;
        fn CFNotificationCenterAddObserver(
            center: *mut c_void,
            observer: *const c_void,
            callback: unsafe extern "C" fn(
                *mut c_void,
                *mut c_void,
                *const c_void,
                *const c_void,
                *const c_void,
            ),
            name: *const c_void,
            object: *const c_void,
            suspension_behavior: isize,
        );
        fn CFNotificationCenterRemoveObserver(
            center: *mut c_void,
            observer: *const c_void,
            name: *const c_void,
            object: *const c_void,
        );
    }

    unsafe extern "C" {
        fn arc4random_buf(buf: *mut c_void, nbytes: usize);
        fn cloak_widgetkit_reload_all();
    }

    objc_method!(fn msg_void_ptr_ptr(a: *const c_void, b: *const c_void));
    objc_method!(fn msg_ptr_ptr_usize(a: *const c_void, b: usize) -> *mut c_void);

    #[derive(Default)]
    struct ObserverState {
        registered: bool,
        pending_wakeups: usize,
        closed: bool,
        waker: Option<Waker>,
    }

    static OBSERVER_STATE: LazyLock<Mutex<ObserverState>> = LazyLock::new(Mutex::default);
    static OBSERVER_TOKEN: u8 = 0;

    pub(super) fn is_prod_main_bundle() -> bool {
        static IS_PROD: OnceLock<bool> = OnceLock::new();
        *IS_PROD.get_or_init(|| {
            let _pool = PoolGuard::push();
            let bundle_cls = cls(c"NSBundle");
            if bundle_cls.is_null() {
                return false;
            }
            let main_bundle = unsafe { send_ptr(bundle_cls, c"mainBundle") };
            if main_bundle.is_null() {
                return false;
            }
            let bid_ptr = unsafe { send_ptr(main_bundle, c"bundleIdentifier") };
            let Some(bid) = (unsafe { ns_string_to_rust(bid_ptr) }) else {
                return false;
            };
            if bid != PROD_BUNDLE_ID {
                return false;
            }
            let path_ptr = unsafe { send_ptr(main_bundle, c"bundlePath") };
            let Some(path) = (unsafe { ns_string_to_rust(path_ptr) }) else {
                return false;
            };
            let Some(name) = Path::new(&path).file_name().and_then(|n| n.to_str()) else {
                return false;
            };
            name.ends_with(".app") && !name.to_ascii_lowercase().starts_with("cloak dev")
        })
    }

    unsafe fn with_suite_defaults<R>(f: impl FnOnce(*mut c_void) -> R) -> Option<R> {
        let _pool = PoolGuard::push();
        let defaults_cls = cls(c"NSUserDefaults");
        if defaults_cls.is_null() {
            return None;
        }
        let alloc = unsafe { send_ptr(defaults_cls, c"alloc") };
        let suite = CfStr::new(MACOS_WIDGET_APP_GROUP);
        let owned = if !alloc.is_null()
            && let Some(ref s) = suite
        {
            unsafe { send_ptr_ptr(alloc, c"initWithSuiteName:", s.as_ptr()) }
        } else {
            if !alloc.is_null() {
                unsafe { objc_release(alloc) };
            }
            ptr::null_mut()
        };
        if owned.is_null() {
            return None;
        }
        let res = f(owned);
        unsafe { objc_release(owned) };
        Some(res)
    }

    fn generate_hex_token_64() -> String {
        use std::fmt::Write as _;
        let mut bytes = [0u8; 32];
        unsafe { arc4random_buf(bytes.as_mut_ptr().cast(), bytes.len()) };
        if bytes.iter().all(|&b| b == 0) {
            let fallback = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(1u128, |d| d.as_nanos());
            bytes[..16].copy_from_slice(&fallback.to_le_bytes());
        }
        let mut out = String::with_capacity(64);
        for b in bytes {
            let _ = write!(out, "{b:02x}");
        }
        out
    }

    pub(super) fn read_url_token() -> Option<String> {
        unsafe {
            with_suite_defaults(|defaults| {
                let key = CfStr::new(URL_TOKEN_KEY)?;
                let raw = send_ptr_ptr(defaults, c"stringForKey:", key.as_ptr());
                ns_string_to_rust(raw).filter(|s| s.len() >= 32)
            })
            .flatten()
        }
    }

    pub(super) fn ensure_url_token() -> Option<String> {
        if let Some(existing) = read_url_token() {
            return Some(existing);
        }
        let token = generate_hex_token_64();
        let written = unsafe {
            with_suite_defaults(|defaults| {
                let (Some(key), Some(val)) = (CfStr::new(URL_TOKEN_KEY), CfStr::new(&token)) else {
                    return false;
                };
                msg_void_ptr_ptr(
                    defaults,
                    sel(c"setObject:forKey:"),
                    val.as_ptr(),
                    key.as_ptr(),
                );
                send_void(defaults, c"synchronize");
                true
            })
            .unwrap_or(false)
        };
        written.then_some(token)
    }

    pub(super) fn write_snapshot_bytes(bytes: &[u8]) {
        unsafe {
            with_suite_defaults(|defaults| {
                let data_cls = cls(c"NSData");
                let Some(key) = CfStr::new(SNAPSHOT_KEY) else {
                    return;
                };
                if data_cls.is_null() {
                    return;
                }
                let ns_data = msg_ptr_ptr_usize(
                    data_cls,
                    sel(c"dataWithBytes:length:"),
                    bytes.as_ptr().cast(),
                    bytes.len(),
                );
                if ns_data.is_null() {
                    return;
                }
                msg_void_ptr_ptr(
                    defaults,
                    sel(c"setObject:forKey:"),
                    ns_data.cast_const(),
                    key.as_ptr(),
                );
                send_void(defaults, c"synchronize");
            });
        }
    }

    pub(super) fn take_pending_command_bytes() -> Option<Vec<u8>> {
        unsafe {
            with_suite_defaults(|defaults| {
                let key = CfStr::new(COMMAND_KEY)?;
                let ns_data = send_ptr_ptr(defaults, c"dataForKey:", key.as_ptr());
                if ns_data.is_null() {
                    return None;
                }
                let len = send_usize(ns_data, c"length");
                let raw_ptr = send_ptr(ns_data, c"bytes");
                let copied = if len > 0 && len <= 64 * 1024 && !raw_ptr.is_null() {
                    Some(std::slice::from_raw_parts(raw_ptr.cast::<u8>(), len).to_vec())
                } else {
                    None
                };
                send_void_ptr(defaults, c"removeObjectForKey:", key.as_ptr());
                send_void(defaults, c"synchronize");
                copied
            })
            .flatten()
        }
    }

    unsafe extern "C" fn on_darwin_widget_command(
        _center: *mut c_void,
        _observer: *mut c_void,
        _name: *const c_void,
        _object: *const c_void,
        _user_info: *const c_void,
    ) {
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let Ok(mut st) = OBSERVER_STATE.lock() else {
                return;
            };
            if st.closed {
                return;
            }
            st.pending_wakeups = st.pending_wakeups.saturating_add(1);
            let waker = st.waker.take();
            drop(st);
            if let Some(w) = waker {
                w.wake();
            }
        }));
    }

    pub(super) fn register_observer() {
        let Ok(mut st) = OBSERVER_STATE.lock() else {
            return;
        };
        st.closed = false;
        if st.registered {
            return;
        }
        let Some(name) = CfStr::new(MACOS_WIDGET_DARWIN_NOTIFICATION) else {
            return;
        };
        let center = unsafe { CFNotificationCenterGetDarwinNotifyCenter() };
        if center.is_null() {
            return;
        }
        let token_ptr = (&raw const OBSERVER_TOKEN).cast::<c_void>();
        unsafe {
            CFNotificationCenterAddObserver(
                center,
                token_ptr,
                on_darwin_widget_command,
                name.as_ptr(),
                ptr::null(),
                CF_NOTIFICATION_DELIVER_IMMEDIATELY,
            );
        }
        st.registered = true;
    }

    pub(super) fn shutdown_observer() {
        let (was_registered, waker) = match OBSERVER_STATE.lock() {
            Ok(mut st) => {
                st.closed = true;
                st.pending_wakeups = 0;
                let reg = st.registered;
                st.registered = false;
                (reg, st.waker.take())
            }
            Err(_) => return,
        };
        if was_registered && let Some(name) = CfStr::new(MACOS_WIDGET_DARWIN_NOTIFICATION) {
            let center = unsafe { CFNotificationCenterGetDarwinNotifyCenter() };
            if !center.is_null() {
                let token_ptr = (&raw const OBSERVER_TOKEN).cast::<c_void>();
                unsafe {
                    CFNotificationCenterRemoveObserver(
                        center,
                        token_ptr,
                        name.as_ptr(),
                        ptr::null(),
                    );
                }
            }
        }
        if let Some(w) = waker {
            w.wake();
        }
    }

    pub(super) async fn next_wakeup() -> bool {
        std::future::poll_fn(|cx| {
            let Ok(mut st) = OBSERVER_STATE.lock() else {
                return Poll::Ready(false);
            };
            if st.pending_wakeups > 0 {
                st.pending_wakeups -= 1;
                return Poll::Ready(true);
            }
            if st.closed {
                return Poll::Ready(false);
            }
            st.waker = Some(cx.waker().clone());
            Poll::Pending
        })
        .await
    }

    pub(super) fn reload_widgets() {
        let _pool = PoolGuard::push();
        unsafe { cloak_widgetkit_reload_all() };
    }
}
