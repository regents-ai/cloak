//! Permissioned macOS Personal Data connectors (Calendar, Reminders, and Contacts)
//! matching `0.11.12` `PersonalDataConnectors` (`EventKit.framework` & `Contacts.framework`).
//!
//! Strictly opt-in and local-only: each source has independent macOS permission status,
//! independent request/fetch functions, and zero implicit cross-source access.

use serde::{Deserialize, Serialize};

/// Independent macOS Personal Data source selectable in `Local -> Local Access`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PersonalDataSource {
    Calendar,
    Reminders,
    Contacts,
}

impl PersonalDataSource {
    pub const ALL: [Self; 3] = [Self::Calendar, Self::Reminders, Self::Contacts];

    pub const fn title(self) -> &'static str {
        match self {
            Self::Calendar => "Calendar",
            Self::Reminders => "Reminders",
            Self::Contacts => "Contacts",
        }
    }

    pub const fn privacy_settings_url(self) -> &'static str {
        match self {
            Self::Calendar => {
                "x-apple.systempreferences:com.apple.preference.security?Privacy_Calendars"
            }
            Self::Reminders => {
                "x-apple.systempreferences:com.apple.preference.security?Privacy_Reminders"
            }
            Self::Contacts => {
                "x-apple.systempreferences:com.apple.preference.security?Privacy_Contacts"
            }
        }
    }
}

/// Live OS TCC authorization status for one Personal Data source.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PersonalDataAccessStatus {
    #[default]
    NotDetermined,
    Authorized,
    Denied,
    Restricted,
    Unavailable,
}

impl PersonalDataAccessStatus {
    pub const fn label(self) -> &'static str {
        match self {
            Self::NotDetermined => "Not requested",
            Self::Authorized => "Allowed",
            Self::Denied => "Denied",
            Self::Restricted => "Restricted",
            Self::Unavailable => "Unavailable",
        }
    }

    pub const fn is_authorized(self) -> bool {
        matches!(self, Self::Authorized)
    }

    pub const fn needs_system_settings(self) -> bool {
        matches!(self, Self::Denied | Self::Restricted)
    }
}

/// Point-in-time macOS authorization statuses for Calendar, Reminders, and Contacts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PersonalDataStatuses {
    pub calendar: PersonalDataAccessStatus,
    pub reminders: PersonalDataAccessStatus,
    pub contacts: PersonalDataAccessStatus,
}

impl PersonalDataStatuses {
    pub const fn status_for(self, source: PersonalDataSource) -> PersonalDataAccessStatus {
        match source {
            PersonalDataSource::Calendar => self.calendar,
            PersonalDataSource::Reminders => self.reminders,
            PersonalDataSource::Contacts => self.contacts,
        }
    }
}

/// Queries live authorization status for Calendar, Reminders, and Contacts without prompting.
pub fn personal_data_statuses() -> PersonalDataStatuses {
    #[cfg(target_os = "macos")]
    {
        PersonalDataStatuses {
            calendar: macos_impl::calendar_status(),
            reminders: macos_impl::reminders_status(),
            contacts: macos_impl::contacts_status(),
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        PersonalDataStatuses {
            calendar: PersonalDataAccessStatus::Unavailable,
            reminders: PersonalDataAccessStatus::Unavailable,
            contacts: PersonalDataAccessStatus::Unavailable,
        }
    }
}

/// Requests macOS TCC permission for a single Personal Data source (blocking up to 60s).
/// Returns `true` iff macOS authorized full read access for `source`.
pub fn request_personal_data_access(source: PersonalDataSource) -> bool {
    #[cfg(target_os = "macos")]
    {
        match source {
            PersonalDataSource::Calendar => macos_impl::request_calendar_access(),
            PersonalDataSource::Reminders => macos_impl::request_reminders_access(),
            PersonalDataSource::Contacts => macos_impl::request_contacts_access(),
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = source;
        false
    }
}

/// Fetches up to `limit` upcoming Calendar events in the next `days` days if Calendar is authorized.
pub fn fetch_upcoming_calendar_lines(days: u32, limit: usize) -> Vec<String> {
    #[cfg(target_os = "macos")]
    {
        macos_impl::upcoming_calendar_lines(days, limit)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (days, limit);
        Vec::new()
    }
}

/// Fetches up to `limit` incomplete Reminders if Reminders is authorized.
pub fn fetch_open_reminder_lines(limit: usize) -> Vec<String> {
    #[cfg(target_os = "macos")]
    {
        macos_impl::open_reminder_lines(limit)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = limit;
        Vec::new()
    }
}

/// Looks up up to `limit` Contacts whose name matches tokens (>= 3 alnum chars) in `query`.
/// Never enumerates the whole address book.
pub fn fetch_matching_contact_lines(query: &str, limit: usize) -> Vec<String> {
    #[cfg(target_os = "macos")]
    {
        macos_impl::matching_contact_lines(query, limit)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (query, limit);
        Vec::new()
    }
}

#[cfg(target_os = "macos")]
mod macos_impl {
    use super::PersonalDataAccessStatus;
    use crate::macos::cf::CfStr;
    use crate::macos::objc::{
        PoolGuard, alloc_init, cls, ns_string_to_rust, responds_to, sel, send_bool, send_ptr,
        send_ptr_ptr, send_usize, send_void_ptr, set_cf_str,
    };
    use crate::macos::{objc_method, objc_release};
    use std::collections::BTreeSet;
    use std::ffi::{c_int, c_ulong, c_void};
    use std::ptr;
    use std::sync::{Arc, Condvar, Mutex};
    use std::time::Duration;

    const EK_ENTITY_EVENT: usize = 0;
    const EK_ENTITY_REMINDER: usize = 1;
    const CN_ENTITY_CONTACTS: isize = 0;
    const BLOCK_HAS_COPY_DISPOSE: c_int = 1 << 25;
    const REQUEST_TIMEOUT: Duration = Duration::from_secs(60);
    const FETCH_TIMEOUT: Duration = Duration::from_secs(10);

    #[link(name = "EventKit", kind = "framework")]
    unsafe extern "C" {
        static EKEventStoreChangedNotification: *const c_void;
    }

    #[link(name = "Contacts", kind = "framework")]
    unsafe extern "C" {
        static CNContactGivenNameKey: *const c_void;
        static CNContactFamilyNameKey: *const c_void;
        static CNContactOrganizationNameKey: *const c_void;
        static CNContactEmailAddressesKey: *const c_void;
        static CNContactPhoneNumbersKey: *const c_void;
    }

    unsafe extern "C" {
        static _NSConcreteStackBlock: [usize; 32];
    }

    objc_method!(fn msg_isize_usize(arg: usize) -> isize);
    objc_method!(fn msg_isize_isize(arg: isize) -> isize);
    objc_method!(fn msg_f64() -> f64);
    objc_method!(fn msg_ptr_f64(arg: f64) -> *mut c_void);
    objc_method!(fn msg_ptr_usize(arg: usize) -> *mut c_void);
    objc_method!(fn msg_ptr_ptr_usize(a: *const c_void, b: usize) -> *mut c_void);
    objc_method!(fn msg_ptr_3(a: *const c_void, b: *const c_void, c: *const c_void) -> *mut c_void);
    objc_method!(fn msg_void_block(block: *mut BoolReplyBlock));
    objc_method!(fn msg_void_isize_block(entity: isize, block: *mut BoolReplyBlock));
    objc_method!(fn msg_void_usize_block(entity: usize, block: *mut BoolReplyBlock));
    objc_method!(fn msg_ptr_pred_rem_block(pred: *const c_void, block: *mut RemindersReplyBlock) -> *mut c_void);

    struct OwnedObj(*mut c_void);

    impl Drop for OwnedObj {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe { objc_release(self.0) };
                self.0 = ptr::null_mut();
            }
        }
    }

    struct BoolWaitState {
        outcome: Mutex<Option<bool>>,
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
    struct BoolReplyBlock {
        isa: *const c_void,
        flags: c_int,
        reserved: c_int,
        invoke: unsafe extern "C" fn(*mut BoolReplyBlock, i8, *mut c_void),
        descriptor: *const BlockDescriptor,
        state: *const BoolWaitState,
    }

    unsafe extern "C" fn bool_reply_copy(_dst: *mut c_void, src: *const c_void) {
        let state = unsafe { (*(src as *const BoolReplyBlock)).state };
        if !state.is_null() {
            unsafe { Arc::increment_strong_count(state) };
        }
    }

    unsafe extern "C" fn bool_reply_dispose(src: *mut c_void) {
        let state = unsafe { (*(src as *const BoolReplyBlock)).state };
        if !state.is_null() {
            drop(unsafe { Arc::from_raw(state) });
        }
    }

    unsafe extern "C" fn bool_reply_invoke(
        block: *mut BoolReplyBlock,
        granted: i8,
        _error: *mut c_void,
    ) {
        let _pool = PoolGuard::push();
        if block.is_null() {
            return;
        }
        let state_ptr = unsafe { (*block).state };
        if state_ptr.is_null() {
            return;
        }
        let state = unsafe { &*state_ptr };
        if let Ok(mut guard) = state.outcome.lock() {
            *guard = Some(granted != 0);
            state.condvar.notify_one();
        }
    }

    static BOOL_REPLY_DESCRIPTOR: BlockDescriptor = BlockDescriptor {
        reserved: 0,
        size: std::mem::size_of::<BoolReplyBlock>() as c_ulong,
        copy_helper: bool_reply_copy,
        dispose_helper: bool_reply_dispose,
    };

    struct ArcPtrGuard<T>(*const T);

    impl<T> Drop for ArcPtrGuard<T> {
        fn drop(&mut self) {
            if !self.0.is_null() {
                drop(unsafe { Arc::from_raw(self.0) });
            }
        }
    }

    fn wait_bool_block(dispatch: impl FnOnce(*mut BoolReplyBlock)) -> bool {
        let shared = Arc::new(BoolWaitState {
            outcome: Mutex::new(None),
            condvar: Condvar::new(),
        });
        let raw_state = Arc::into_raw(Arc::clone(&shared));
        let _guard = ArcPtrGuard(raw_state);
        let mut block = BoolReplyBlock {
            isa: (&raw const _NSConcreteStackBlock).cast(),
            flags: BLOCK_HAS_COPY_DISPOSE,
            reserved: 0,
            invoke: bool_reply_invoke,
            descriptor: &raw const BOOL_REPLY_DESCRIPTOR,
            state: raw_state,
        };
        dispatch(&mut block);
        let Ok(guard) = shared.outcome.lock() else {
            return false;
        };
        let Ok((mut guard, _)) =
            shared
                .condvar
                .wait_timeout_while(guard, REQUEST_TIMEOUT, |slot| slot.is_none())
        else {
            return false;
        };
        guard.take().unwrap_or(false)
    }

    struct RemindersWaitState {
        limit: usize,
        outcome: Mutex<Option<Vec<String>>>,
        condvar: Condvar,
    }

    #[repr(C)]
    struct RemindersReplyBlock {
        isa: *const c_void,
        flags: c_int,
        reserved: c_int,
        invoke: unsafe extern "C" fn(*mut RemindersReplyBlock, *mut c_void),
        descriptor: *const BlockDescriptor,
        state: *const RemindersWaitState,
    }

    unsafe extern "C" fn reminders_reply_copy(_dst: *mut c_void, src: *const c_void) {
        let state = unsafe { (*(src as *const RemindersReplyBlock)).state };
        if !state.is_null() {
            unsafe { Arc::increment_strong_count(state) };
        }
    }

    unsafe extern "C" fn reminders_reply_dispose(src: *mut c_void) {
        let state = unsafe { (*(src as *const RemindersReplyBlock)).state };
        if !state.is_null() {
            drop(unsafe { Arc::from_raw(state) });
        }
    }

    unsafe extern "C" fn reminders_reply_invoke(
        block: *mut RemindersReplyBlock,
        ns_array: *mut c_void,
    ) {
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _pool = PoolGuard::push();
            if block.is_null() {
                return;
            }
            let state_ptr = unsafe { (*block).state };
            if state_ptr.is_null() {
                return;
            }
            let state = unsafe { &*state_ptr };
            let lines = unsafe { format_reminders_array(ns_array, state.limit) };
            if let Ok(mut guard) = state.outcome.lock() {
                *guard = Some(lines);
                state.condvar.notify_one();
            }
        }));
    }

    static REMINDERS_REPLY_DESCRIPTOR: BlockDescriptor = BlockDescriptor {
        reserved: 0,
        size: std::mem::size_of::<RemindersReplyBlock>() as c_ulong,
        copy_helper: reminders_reply_copy,
        dispose_helper: reminders_reply_dispose,
    };

    fn make_posix_date_formatter(format: &str) -> Option<OwnedObj> {
        let fmt_cls = cls(c"NSDateFormatter");
        if fmt_cls.is_null() {
            return None;
        }
        let fmt = unsafe { alloc_init(fmt_cls) };
        if fmt.is_null() {
            return None;
        }
        let owned = OwnedObj(fmt);
        let loc_cls = cls(c"NSLocale");
        if !loc_cls.is_null()
            && let Some(loc_id) = CfStr::new("en_US_POSIX")
        {
            let loc =
                unsafe { send_ptr_ptr(loc_cls, c"localeWithLocaleIdentifier:", loc_id.as_ptr()) };
            if !loc.is_null() {
                unsafe { send_void_ptr(owned.0, c"setLocale:", loc.cast_const()) };
            }
        }
        unsafe { set_cf_str(owned.0, c"setDateFormat:", format) };
        Some(owned)
    }

    unsafe fn format_ns_date(formatter: *mut c_void, ns_date: *mut c_void) -> Option<String> {
        if formatter.is_null() || ns_date.is_null() {
            return None;
        }
        let formatted =
            unsafe { send_ptr_ptr(formatter, c"stringFromDate:", ns_date.cast_const()) };
        unsafe { ns_string_to_rust(formatted) }
    }

    unsafe fn format_reminders_array(ns_array: *mut c_void, limit: usize) -> Vec<String> {
        if ns_array.is_null() || limit == 0 {
            return Vec::new();
        }
        let count = unsafe { send_usize(ns_array, c"count") };
        if count == 0 {
            return Vec::new();
        }
        let cal_cls = cls(c"NSCalendar");
        let cur_cal = if cal_cls.is_null() {
            ptr::null_mut()
        } else {
            unsafe { send_ptr(cal_cls, c"currentCalendar") }
        };
        let df = make_posix_date_formatter("MMM d");
        let mut items: Vec<(f64, String)> = Vec::with_capacity(count.min(64));
        for i in 0..count {
            let rem = unsafe { msg_ptr_usize(ns_array, sel(c"objectAtIndex:"), i) };
            if rem.is_null() {
                continue;
            }
            let title_ns = unsafe { send_ptr(rem, c"title") };
            let title = unsafe { ns_string_to_rust(title_ns) }
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "(Untitled reminder)".to_owned());
            let cal_obj = unsafe { send_ptr(rem, c"calendar") };
            let cal_title = if cal_obj.is_null() {
                None
            } else {
                unsafe { ns_string_to_rust(send_ptr(cal_obj, c"title")) }
                    .map(|s| s.trim().to_owned())
                    .filter(|s| !s.is_empty())
            };
            let comps = unsafe { send_ptr(rem, c"dueDateComponents") };
            let due_date = if !comps.is_null() && !cur_cal.is_null() {
                unsafe { send_ptr_ptr(cur_cal, c"dateFromComponents:", comps.cast_const()) }
            } else {
                ptr::null_mut()
            };
            let sort_key = if !due_date.is_null() {
                unsafe { msg_f64(due_date, sel(c"timeIntervalSince1970")) }
            } else {
                f64::INFINITY
            };
            let due_str = df
                .as_ref()
                .and_then(|f| unsafe { format_ns_date(f.0, due_date) })
                .map(|d| format!("due {d}"));
            let mut meta = Vec::new();
            if let Some(ct) = cal_title {
                meta.push(ct);
            }
            if let Some(ds) = due_str {
                meta.push(ds);
            }
            let line = if meta.is_empty() {
                format!("- {title}")
            } else {
                format!("- {title} ({})", meta.join(", "))
            };
            items.push((sort_key, line));
        }
        items.sort_by(|a, b| a.0.total_cmp(&b.0));
        items
            .into_iter()
            .take(limit)
            .map(|(_, line)| line)
            .collect()
    }

    fn ek_status(entity_type: usize) -> PersonalDataAccessStatus {
        let _pool = PoolGuard::push();
        if unsafe { EKEventStoreChangedNotification }.is_null() {
            return PersonalDataAccessStatus::Unavailable;
        }
        let store_cls = cls(c"EKEventStore");
        if store_cls.is_null() {
            return PersonalDataAccessStatus::Unavailable;
        }
        match unsafe {
            msg_isize_usize(
                store_cls,
                sel(c"authorizationStatusForEntityType:"),
                entity_type,
            )
        } {
            0 => PersonalDataAccessStatus::NotDetermined,
            1 => PersonalDataAccessStatus::Restricted,
            2 | 4 => PersonalDataAccessStatus::Denied,
            3 => PersonalDataAccessStatus::Authorized,
            _ => PersonalDataAccessStatus::Denied,
        }
    }

    pub(super) fn calendar_status() -> PersonalDataAccessStatus {
        ek_status(EK_ENTITY_EVENT)
    }

    pub(super) fn reminders_status() -> PersonalDataAccessStatus {
        ek_status(EK_ENTITY_REMINDER)
    }

    pub(super) fn contacts_status() -> PersonalDataAccessStatus {
        let _pool = PoolGuard::push();
        if unsafe { CNContactGivenNameKey }.is_null() {
            return PersonalDataAccessStatus::Unavailable;
        }
        let store_cls = cls(c"CNContactStore");
        if store_cls.is_null() {
            return PersonalDataAccessStatus::Unavailable;
        }
        match unsafe {
            msg_isize_isize(
                store_cls,
                sel(c"authorizationStatusForEntityType:"),
                CN_ENTITY_CONTACTS,
            )
        } {
            0 => PersonalDataAccessStatus::NotDetermined,
            1 => PersonalDataAccessStatus::Restricted,
            2 => PersonalDataAccessStatus::Denied,
            3 => PersonalDataAccessStatus::Authorized,
            _ => PersonalDataAccessStatus::Denied,
        }
    }

    pub(super) fn request_calendar_access() -> bool {
        let _pool = PoolGuard::push();
        if calendar_status().is_authorized() {
            return true;
        }
        let store_cls = cls(c"EKEventStore");
        if store_cls.is_null() {
            return false;
        }
        let store = OwnedObj(unsafe { alloc_init(store_cls) });
        if store.0.is_null() {
            return false;
        }
        wait_bool_block(|block| unsafe {
            if responds_to(store.0, c"requestFullAccessToEventsWithCompletion:") {
                msg_void_block(
                    store.0,
                    sel(c"requestFullAccessToEventsWithCompletion:"),
                    block,
                );
            } else {
                msg_void_usize_block(
                    store.0,
                    sel(c"requestAccessToEntityType:completion:"),
                    EK_ENTITY_EVENT,
                    block,
                );
            }
        })
    }

    pub(super) fn request_reminders_access() -> bool {
        let _pool = PoolGuard::push();
        if reminders_status().is_authorized() {
            return true;
        }
        let store_cls = cls(c"EKEventStore");
        if store_cls.is_null() {
            return false;
        }
        let store = OwnedObj(unsafe { alloc_init(store_cls) });
        if store.0.is_null() {
            return false;
        }
        wait_bool_block(|block| unsafe {
            if responds_to(store.0, c"requestFullAccessToRemindersWithCompletion:") {
                msg_void_block(
                    store.0,
                    sel(c"requestFullAccessToRemindersWithCompletion:"),
                    block,
                );
            } else {
                msg_void_usize_block(
                    store.0,
                    sel(c"requestAccessToEntityType:completion:"),
                    EK_ENTITY_REMINDER,
                    block,
                );
            }
        })
    }

    pub(super) fn request_contacts_access() -> bool {
        let _pool = PoolGuard::push();
        if contacts_status().is_authorized() {
            return true;
        }
        let store_cls = cls(c"CNContactStore");
        if store_cls.is_null() {
            return false;
        }
        let store = OwnedObj(unsafe { alloc_init(store_cls) });
        if store.0.is_null() {
            return false;
        }
        wait_bool_block(|block| unsafe {
            msg_void_isize_block(
                store.0,
                sel(c"requestAccessForEntityType:completionHandler:"),
                CN_ENTITY_CONTACTS,
                block,
            );
        })
    }

    pub(super) fn upcoming_calendar_lines(days: u32, limit: usize) -> Vec<String> {
        let _pool = PoolGuard::push();
        if !calendar_status().is_authorized() || limit == 0 {
            return Vec::new();
        }
        let (store_cls, date_cls) = (cls(c"EKEventStore"), cls(c"NSDate"));
        if store_cls.is_null() || date_cls.is_null() {
            return Vec::new();
        }
        let store = OwnedObj(unsafe { alloc_init(store_cls) });
        if store.0.is_null() {
            return Vec::new();
        }
        let now_date = unsafe { send_ptr(date_cls, c"date") };
        let span_secs = f64::from(days.max(1)) * 86_400.0;
        let end_date =
            unsafe { msg_ptr_f64(date_cls, sel(c"dateWithTimeIntervalSinceNow:"), span_secs) };
        if now_date.is_null() || end_date.is_null() {
            return Vec::new();
        }
        let pred = unsafe {
            msg_ptr_3(
                store.0,
                sel(c"predicateForEventsWithStartDate:endDate:calendars:"),
                now_date.cast_const(),
                end_date.cast_const(),
                ptr::null(),
            )
        };
        if pred.is_null() {
            return Vec::new();
        }
        let events =
            unsafe { send_ptr_ptr(store.0, c"eventsMatchingPredicate:", pred.cast_const()) };
        if events.is_null() {
            return Vec::new();
        }
        let count = unsafe { send_usize(events, c"count") };
        if count == 0 {
            return Vec::new();
        }
        let dt_fmt = make_posix_date_formatter("EEE MMM d, HH:mm");
        let day_fmt = make_posix_date_formatter("EEE MMM d");
        let mut items: Vec<(f64, String)> = Vec::with_capacity(count.min(64));
        for i in 0..count {
            let ev = unsafe { msg_ptr_usize(events, sel(c"objectAtIndex:"), i) };
            if ev.is_null() {
                continue;
            }
            let start = unsafe { send_ptr(ev, c"startDate") };
            let ts = if start.is_null() {
                f64::INFINITY
            } else {
                unsafe { msg_f64(start, sel(c"timeIntervalSince1970")) }
            };
            let title = unsafe { ns_string_to_rust(send_ptr(ev, c"title")) }
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "(Untitled event)".to_owned());
            let all_day = unsafe { send_bool(ev, c"isAllDay") };
            let when = if all_day {
                day_fmt
                    .as_ref()
                    .and_then(|f| unsafe { format_ns_date(f.0, start) })
                    .map(|d| format!("{d} (All day)"))
                    .unwrap_or_else(|| "All day".to_owned())
            } else {
                dt_fmt
                    .as_ref()
                    .and_then(|f| unsafe { format_ns_date(f.0, start) })
                    .unwrap_or_else(|| "Upcoming".to_owned())
            };
            let location = unsafe { ns_string_to_rust(send_ptr(ev, c"location")) }
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty());
            let line = match location {
                Some(loc) => format!("- {when}: {title} @ {loc}"),
                None => format!("- {when}: {title}"),
            };
            items.push((ts, line));
        }
        items.sort_by(|a, b| a.0.total_cmp(&b.0));
        items
            .into_iter()
            .take(limit)
            .map(|(_, line)| line)
            .collect()
    }

    pub(super) fn open_reminder_lines(limit: usize) -> Vec<String> {
        let _pool = PoolGuard::push();
        if !reminders_status().is_authorized() || limit == 0 {
            return Vec::new();
        }
        let store_cls = cls(c"EKEventStore");
        if store_cls.is_null() {
            return Vec::new();
        }
        let store = OwnedObj(unsafe { alloc_init(store_cls) });
        if store.0.is_null() {
            return Vec::new();
        }
        let pred = unsafe {
            msg_ptr_3(
                store.0,
                sel(c"predicateForIncompleteRemindersWithDueDateStarting:ending:calendars:"),
                ptr::null(),
                ptr::null(),
                ptr::null(),
            )
        };
        if pred.is_null() {
            return Vec::new();
        }
        let shared = Arc::new(RemindersWaitState {
            limit,
            outcome: Mutex::new(None),
            condvar: Condvar::new(),
        });
        let raw_state = Arc::into_raw(Arc::clone(&shared));
        let _guard = ArcPtrGuard(raw_state);
        let mut block = RemindersReplyBlock {
            isa: (&raw const _NSConcreteStackBlock).cast(),
            flags: BLOCK_HAS_COPY_DISPOSE,
            reserved: 0,
            invoke: reminders_reply_invoke,
            descriptor: &raw const REMINDERS_REPLY_DESCRIPTOR,
            state: raw_state,
        };
        unsafe {
            let _ = msg_ptr_pred_rem_block(
                store.0,
                sel(c"fetchRemindersMatchingPredicate:completion:"),
                pred.cast_const(),
                &mut block,
            );
        }
        let Ok(guard) = shared.outcome.lock() else {
            return Vec::new();
        };
        let Ok((mut guard, _)) = shared
            .condvar
            .wait_timeout_while(guard, FETCH_TIMEOUT, |slot| slot.is_none())
        else {
            return Vec::new();
        };
        guard.take().unwrap_or_default()
    }

    pub(super) fn matching_contact_lines(query: &str, limit: usize) -> Vec<String> {
        let _pool = PoolGuard::push();
        if !contacts_status().is_authorized() || limit == 0 {
            return Vec::new();
        }
        let mut tokens: BTreeSet<&str> = BTreeSet::new();
        for tok in query.split(|c: char| !c.is_alphanumeric()) {
            let t = tok.trim();
            if t.chars().count() >= 3 {
                tokens.insert(t);
            }
        }
        if tokens.is_empty() {
            return Vec::new();
        }
        let (store_cls, contact_cls, array_cls) =
            (cls(c"CNContactStore"), cls(c"CNContact"), cls(c"NSArray"));
        if store_cls.is_null() || contact_cls.is_null() || array_cls.is_null() {
            return Vec::new();
        }
        let store = OwnedObj(unsafe { alloc_init(store_cls) });
        if store.0.is_null() {
            return Vec::new();
        }
        let key_ptrs: [*const c_void; 5] = unsafe {
            [
                CNContactGivenNameKey,
                CNContactFamilyNameKey,
                CNContactOrganizationNameKey,
                CNContactEmailAddressesKey,
                CNContactPhoneNumbersKey,
            ]
        };
        if key_ptrs.iter().any(|p| p.is_null()) {
            return Vec::new();
        }
        let keys_array = unsafe {
            msg_ptr_ptr_usize(
                array_cls,
                sel(c"arrayWithObjects:count:"),
                key_ptrs.as_ptr().cast(),
                key_ptrs.len(),
            )
        };
        if keys_array.is_null() {
            return Vec::new();
        }

        let mut seen_ids: BTreeSet<String> = BTreeSet::new();
        let mut lines: Vec<String> = Vec::new();
        for token in tokens.into_iter().take(8) {
            if lines.len() >= limit {
                break;
            }
            let Some(tok_cf) = CfStr::new(token) else {
                continue;
            };
            let pred = unsafe {
                send_ptr_ptr(
                    contact_cls,
                    c"predicateForContactsMatchingName:",
                    tok_cf.as_ptr(),
                )
            };
            if pred.is_null() {
                continue;
            }
            let mut err_ptr: *mut c_void = ptr::null_mut();
            let contacts = unsafe {
                msg_ptr_3(
                    store.0,
                    sel(c"unifiedContactsMatchingPredicate:keysToFetch:error:"),
                    pred.cast_const(),
                    keys_array.cast_const(),
                    (&raw mut err_ptr).cast(),
                )
            };
            if contacts.is_null() {
                continue;
            }
            let count = unsafe { send_usize(contacts, c"count") };
            for i in 0..count {
                if lines.len() >= limit {
                    break;
                }
                let c = unsafe { msg_ptr_usize(contacts, sel(c"objectAtIndex:"), i) };
                if c.is_null() {
                    continue;
                }
                let id =
                    unsafe { ns_string_to_rust(send_ptr(c, c"identifier")) }.unwrap_or_default();
                if id.is_empty() || !seen_ids.insert(id) {
                    continue;
                }
                let given =
                    unsafe { ns_string_to_rust(send_ptr(c, c"givenName")) }.unwrap_or_default();
                let family =
                    unsafe { ns_string_to_rust(send_ptr(c, c"familyName")) }.unwrap_or_default();
                let org = unsafe { ns_string_to_rust(send_ptr(c, c"organizationName")) }
                    .unwrap_or_default();
                let full = [given.trim(), family.trim()]
                    .into_iter()
                    .filter(|s| !s.is_empty())
                    .collect::<Vec<_>>()
                    .join(" ");
                let display = if full.is_empty() {
                    org.trim().to_owned()
                } else {
                    full
                };
                if display.is_empty() {
                    continue;
                }
                let mut details: Vec<String> = Vec::new();
                if !org.trim().is_empty() && org.trim() != display {
                    details.push(org.trim().to_owned());
                }
                let emails = unsafe { send_ptr(c, c"emailAddresses") };
                if !emails.is_null() && unsafe { send_usize(emails, c"count") } > 0 {
                    let first = unsafe { msg_ptr_usize(emails, sel(c"objectAtIndex:"), 0) };
                    if !first.is_null()
                        && let Some(val) = unsafe { ns_string_to_rust(send_ptr(first, c"value")) }
                        && !val.trim().is_empty()
                    {
                        details.push(val.trim().to_owned());
                    }
                }
                let phones = unsafe { send_ptr(c, c"phoneNumbers") };
                if !phones.is_null() && unsafe { send_usize(phones, c"count") } > 0 {
                    let first = unsafe { msg_ptr_usize(phones, sel(c"objectAtIndex:"), 0) };
                    if !first.is_null() {
                        let phone_obj = unsafe { send_ptr(first, c"value") };
                        if !phone_obj.is_null()
                            && let Some(num) =
                                unsafe { ns_string_to_rust(send_ptr(phone_obj, c"stringValue")) }
                            && !num.trim().is_empty()
                        {
                            details.push(num.trim().to_owned());
                        }
                    }
                }
                let line = if details.is_empty() {
                    format!("- {display}")
                } else {
                    format!("- {display} — {}", details.join(" · "))
                };
                lines.push(line);
            }
        }
        lines
    }
}
