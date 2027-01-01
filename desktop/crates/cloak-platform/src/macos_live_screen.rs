//! One foreground Accessibility window. Native references stay on its observer thread.
//! Never read field values, take a screenshot or post global input.

use std::ffi::{CStr, c_char, c_void};
use std::ptr;
use std::time::Instant;

type CFTypeRef = *const c_void;

#[repr(C)]
#[derive(Default)]
struct Pair {
    x: f64,
    y: f64,
}

const UTF8: u32 = 0x0800_0100;
const LOST: &str = "Live Screen stopped because the window changed.";
const ACCESS: &str =
    "Allow Cloak in System Settings → Privacy & Security → Accessibility, then try again.";

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFEqual(a: CFTypeRef, b: CFTypeRef) -> u8;
    fn CFRetain(value: CFTypeRef) -> CFTypeRef;
    fn CFRelease(cf: CFTypeRef);
    fn CFGetTypeID(cf: CFTypeRef) -> usize;
    fn CFStringGetTypeID() -> usize;
    fn CFArrayGetTypeID() -> usize;
    fn CFStringCreateWithBytes(
        a: CFTypeRef,
        b: *const u8,
        n: isize,
        enc: u32,
        ext: u8,
    ) -> CFTypeRef;
    fn CFStringGetCString(s: CFTypeRef, buf: *mut c_char, sz: isize, enc: u32) -> u8;
    fn CFArrayGetCount(arr: CFTypeRef) -> isize;
    fn CFArrayGetValueAtIndex(arr: CFTypeRef, idx: isize) -> CFTypeRef;
    static kCFBooleanTrue: CFTypeRef;
}

#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    fn AXUIElementGetTypeID() -> usize;
    fn AXValueGetTypeID() -> usize;
    fn AXValueGetValue(value: CFTypeRef, ty: u32, out: *mut Pair) -> u8;
    fn AXUIElementCopyElementAtPosition(e: CFTypeRef, x: f32, y: f32, out: *mut CFTypeRef) -> i32;
    fn AXUIElementPerformAction(elem: CFTypeRef, action: CFTypeRef) -> i32;
    fn AXUIElementSetMessagingTimeout(elem: CFTypeRef, seconds: f32) -> i32;
    fn AXIsProcessTrusted() -> bool;
    fn AXUIElementCreateSystemWide() -> CFTypeRef;
    fn AXUIElementCopyAttributeValue(elem: CFTypeRef, attr: CFTypeRef, out: *mut CFTypeRef) -> i32;
    fn AXUIElementGetPid(elem: CFTypeRef, pid: *mut i32) -> i32;
}

struct OwnedCf(CFTypeRef);
impl OwnedCf {
    fn new(p: CFTypeRef) -> Option<Self> {
        if p.is_null() { None } else { Some(Self(p)) }
    }
}
impl Drop for OwnedCf {
    fn drop(&mut self) {
        unsafe { CFRelease(self.0) };
    }
}

fn cf_str(s: &str) -> Option<OwnedCf> {
    OwnedCf::new(unsafe {
        CFStringCreateWithBytes(ptr::null(), s.as_ptr(), s.len() as isize, UTF8, 0)
    })
}

const INCOMPLETE: &str = "The window didn’t respond fully. Try again when it’s ready.";
type Read<T> = Result<Option<T>, &'static str>;

fn ax_attr(elem: CFTypeRef, attr: &str) -> Read<OwnedCf> {
    // Unsupported or unset attributes are normal. A failed read could hide a second match.
    if unsafe { CFGetTypeID(elem) != AXUIElementGetTypeID() } {
        return Err(INCOMPLETE);
    }
    let key = cf_str(attr).ok_or(INCOMPLETE)?;
    let mut out = ptr::null();
    match unsafe { AXUIElementCopyAttributeValue(elem, key.0, &mut out) } {
        0 => OwnedCf::new(out).map(Some).ok_or(INCOMPLETE),
        -25205 | -25212 => Ok(None),
        _ => Err(INCOMPLETE),
    }
}

fn ax_string(elem: CFTypeRef, attr: &str) -> Read<String> {
    let Some(val) = ax_attr(elem, attr)? else {
        return Ok(None);
    };
    let mut buf = [0u8; 2048];
    let valid = unsafe {
        CFGetTypeID(val.0) == CFStringGetTypeID()
            && CFStringGetCString(val.0, buf.as_mut_ptr().cast(), buf.len() as isize, UTF8) != 0
    };
    if !valid {
        return Err(INCOMPLETE);
    }
    let text = unsafe { CStr::from_ptr(buf.as_ptr().cast()) }
        .to_str()
        .map_err(|_| INCOMPLETE)?;
    Ok(Some(text.to_owned()))
}

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGEventSourceSecondsSinceLastEventType(state: i32, ty: u32) -> f64;
}

/// Only use existing Accessibility access. The owner enables it in System Settings.
pub fn check_access() -> Result<(), &'static str> {
    if unsafe { AXIsProcessTrusted() } {
        Ok(())
    } else {
        Err(ACCESS)
    }
}

fn flag(elem: CFTypeRef, key: &str) -> Read<bool> {
    Ok(ax_attr(elem, key)?.map(|value| unsafe { CFEqual(value.0, kCFBooleanTrue) != 0 }))
}

fn pair(elem: CFTypeRef, key: &str, kind: u32) -> Result<Pair, &'static str> {
    let value = ax_attr(elem, key)?.ok_or(INCOMPLETE)?;
    let mut xy = Pair::default();
    // AXValue types 1 and 2 are CGPoint and CGSize, both pairs of CGFloat on macOS.
    let valid = unsafe {
        CFGetTypeID(value.0) == AXValueGetTypeID() && AXValueGetValue(value.0, kind, &mut xy) != 0
    };
    (valid && xy.x.is_finite() && xy.y.is_finite())
        .then_some(xy)
        .ok_or(INCOMPLETE)
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Bounds {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

fn bounds(elem: CFTypeRef) -> Result<Bounds, &'static str> {
    let pos = pair(elem, "AXPosition", 1)?;
    let size = pair(elem, "AXSize", 2)?;
    Ok(Bounds {
        x: pos.x.round() as i32,
        y: pos.y.round() as i32,
        width: size.x as u32,
        height: size.y as u32,
    })
}

fn label(elem: CFTypeRef) -> Read<String> {
    for key in ["AXTitle", "AXDescription"] {
        if let Some(value) = ax_string(elem, key)?.filter(|s| !s.trim().is_empty()) {
            return Ok(Some(value));
        }
    }
    Ok(None)
}

pub struct Button {
    element: OwnedCf,
    pub name: String,
    pub enabled: bool,
}

pub struct Window {
    system: OwnedCf,
    window: OwnedCf,
    pub pid: u32,
    pub app: String,
    pub title: String,
    started: Instant,
}

fn focused(system: CFTypeRef) -> Read<(OwnedCf, OwnedCf, u32)> {
    if !unsafe { AXIsProcessTrusted() } {
        return Err(ACCESS);
    }
    // During the initial app switch there can briefly be no focused window.
    // Once attached, current() treats the same transition as a loss of focus.
    let Some(app) = ax_attr(system, "AXFocusedApplication")? else {
        return Ok(None);
    };
    let mut pid = 0;
    if unsafe {
        CFGetTypeID(app.0) != AXUIElementGetTypeID() || AXUIElementGetPid(app.0, &mut pid) != 0
    } || pid <= 0
    {
        return Err(LOST);
    }
    if pid as u32 == std::process::id() {
        return Ok(None);
    }
    let Some(win) = ax_attr(app.0, "AXFocusedWindow")? else {
        return Ok(None);
    };
    if ax_string(win.0, "AXRole")?.as_deref() != Some("AXWindow")
        || flag(win.0, "AXModal")? == Some(true)
        || flag(win.0, "AXMinimized")? == Some(true)
    {
        return Err(LOST);
    }
    Ok(Some((app, win, pid as u32)))
}

impl Window {
    /// The owner switches out of Cloak once. Never follow them on to another window.
    pub fn front() -> Result<Option<Self>, &'static str> {
        let system = OwnedCf::new(unsafe { AXUIElementCreateSystemWide() }).ok_or(ACCESS)?;
        let Some((app, window, pid)) = focused(system.0)? else {
            return Ok(None);
        };
        let app = ax_string(app.0, "AXTitle")?
            .filter(|s| !s.is_empty())
            .ok_or(LOST)?;
        let title = ax_string(window.0, "AXTitle")?.ok_or(LOST)?;
        Ok(Some(Self {
            system,
            window,
            pid,
            app,
            title,
            started: Instant::now(),
        }))
    }

    pub fn current(&self) -> Result<Bounds, &'static str> {
        let (_, win, pid) = focused(self.system.0)?.ok_or(LOST)?;
        if pid != self.pid
            || unsafe { CFEqual(win.0, self.window.0) == 0 }
            || ax_string(win.0, "AXTitle")?.as_ref() != Some(&self.title)
        {
            return Err(LOST);
        }
        // Count physical clicks and key presses since the window was chosen. Never read the keys.
        let since = self.started.elapsed().as_secs_f64();
        if [1, 3, 10, 25]
            .into_iter()
            .any(|event| unsafe { CGEventSourceSecondsSinceLastEventType(1, event) < since })
        {
            return Err("You took control. Live Screen stopped.");
        }
        bounds(win.0)
    }

    /// Only actionable names are observed. A truncated tree cannot establish uniqueness.
    pub fn buttons(&self, active: impl Fn() -> bool) -> Result<Vec<Button>, &'static str> {
        let mut buttons = Vec::new();
        let mut left = 512;
        visit(self.window.0, 0, &mut left, &mut buttons, &active)?;
        Ok(buttons)
    }

    /// A fresh hit test checks occlusion. A web button's text child can be the hit.
    /// Dispatch uses the original element itself, never the hit coordinates.
    pub fn verify(&self, button: &Button) -> Read<Bounds> {
        // Read geometry only for the selected button. An unnamed or unpositioned
        // neighbor must neither hide a duplicate name nor block unrelated actions.
        let elem = button.element.0;
        let b = bounds(elem)?;
        if b.width == 0 || b.height == 0 {
            return Ok(None);
        }
        let x = b.x as f32 + b.width as f32 / 2.;
        let y = b.y as f32 + b.height as f32 / 2.;
        let mut hit = ptr::null();
        if unsafe { AXUIElementCopyElementAtPosition(self.system.0, x, y, &mut hit) } != 0 {
            return Ok(None);
        }
        let mut hit = OwnedCf::new(hit).ok_or(LOST)?;
        for _ in 0..6 {
            if unsafe { CFEqual(hit.0, elem) != 0 } {
                let same = label(elem)?.as_ref() == Some(&button.name)
                    && flag(elem, "AXEnabled")? == Some(true)
                    && bounds(elem)? == b;
                return Ok(same.then_some(b));
            }
            let Some(parent) = ax_attr(hit.0, "AXParent")? else {
                break;
            };
            hit = parent;
        }
        Ok(None)
    }
}

impl Button {
    /// Commit at the last boundary before the synchronous OS call. Cancellation
    /// before commit skips the press. After commit its outcome must be reconciled.
    pub fn press(
        self,
        commit: impl FnOnce() -> Result<bool, &'static str>,
    ) -> Result<(), &'static str> {
        let action = cf_str("AXPress").ok_or(LOST)?;
        if !commit()? {
            return Ok(());
        }
        let code = unsafe { AXUIElementPerformAction(self.element.0, action.0) };
        if code == 0 {
            Ok(())
        } else {
            Err("Check the window. Cloak couldn’t confirm the press and won’t retry it.")
        }
    }
}

fn visit(
    elem: CFTypeRef,
    depth: u8,
    left: &mut usize,
    out: &mut Vec<Button>,
    active: &impl Fn() -> bool,
) -> Result<(), &'static str> {
    if !active() {
        return Err("Live Screen stopped.");
    }
    if *left == 0 || depth > 32 {
        return Err("This window has too many controls. Try a smaller view.");
    }
    *left -= 1;
    if unsafe { CFGetTypeID(elem) != AXUIElementGetTypeID() } {
        return Err(LOST);
    }
    unsafe { AXUIElementSetMessagingTimeout(elem, 0.2) };
    match ax_string(elem, "AXRole")?.as_deref() {
        None => return Err(INCOMPLETE),
        Some("AXButton") => {
            if let Some(name) = label(elem)? {
                out.push(Button {
                    element: OwnedCf(unsafe { CFRetain(elem) }),
                    name,
                    enabled: flag(elem, "AXEnabled")? == Some(true),
                });
            }
            return Ok(());
        }
        Some("AXSheet" | "AXDialog") => return Err("A dialog opened. Finish it yourself."),
        Some("AXTextField" | "AXTextArea" | "AXSecureTextField" | "AXStaticText" | "AXImage") => {
            return Ok(());
        }
        _ => {}
    }
    let children = match ax_attr(elem, "AXVisibleChildren")? {
        Some(children) => children,
        None => match ax_attr(elem, "AXChildren")? {
            Some(children) => children,
            None => return Ok(()),
        },
    };
    if unsafe { CFGetTypeID(children.0) != CFArrayGetTypeID() } {
        return Err(LOST);
    }
    for index in 0..unsafe { CFArrayGetCount(children.0) } {
        let child = unsafe { CFArrayGetValueAtIndex(children.0, index) };
        if child.is_null() {
            return Err(INCOMPLETE);
        }
        visit(child, depth + 1, left, out, active)?;
    }
    Ok(())
}
