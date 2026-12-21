//! Shared atomic window frame persistence and multi-display restoration for the main
//! workspace window and secondary Pop-Out Chat windows.
//!
//! Guarantees:
//! - Captures windowed content size via `window.viewport_size()` (avoiding macOS `+32px`
//!   titlebar height drift across restart/dock cycles) and excludes fullscreen/maximized states.
//! - Restores by `display_uuid` when present, falling back cleanly when a monitor is unplugged.
//! - Writes owner-only (`0o600` on Unix) atomically and handles Windows existing-target `rename`.

use cloak_core::storage::reject_symlink_path;
use gpui_kit::*;
use serde::{Deserialize, Serialize};
use std::fs::{self, OpenOptions};
use std::io::Write as _;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const MACOS_TITLEBAR_CHROME_H: f32 = 32.0;

static WINDOW_FRAME_TMP_SEQ: AtomicU64 = AtomicU64::new(1);

/// Parameterized geometry + storage filename specification for a persisted GPUI window.
#[derive(Debug, Clone, Copy)]
pub struct WindowFrameSpec {
    pub filename: &'static str,
    pub min_width: f32,
    pub min_height: f32,
    pub default_width: f32,
    pub default_height: f32,
}

impl WindowFrameSpec {
    pub fn min_size(self) -> Size<Pixels> {
        size(px(self.min_width), px(self.min_height))
    }

    pub fn default_size(self) -> Size<Pixels> {
        size(px(self.default_width), px(self.default_height))
    }
}

pub const MAIN_WINDOW_FRAME: WindowFrameSpec = WindowFrameSpec {
    filename: "window-frame.json",
    min_width: 320.0,
    min_height: 460.0,
    default_width: 1080.0,
    default_height: 680.0,
};

pub const POPOUT_WINDOW_FRAME: WindowFrameSpec = WindowFrameSpec {
    filename: "popout-window-frame.json",
    min_width: 320.0,
    min_height: 460.0,
    default_width: 640.0,
    default_height: 620.0,
};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PersistedWindowFrame {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_uuid: Option<String>,
}

impl PersistedWindowFrame {
    /// Captures the windowed origin + content size (matching `WindowOptions::window_bounds`
    /// `initWithContentRect:` on macOS and client bounds on Windows/Linux). Returns `None` while
    /// fullscreen or maximized so restore bounds are never clobbered.
    pub fn capture_windowed(window: &Window, cx: &App) -> Option<Self> {
        if window.is_fullscreen()
            || window.is_maximized()
            || !matches!(window.window_bounds(), WindowBounds::Windowed(_))
        {
            return None;
        }
        let origin = window.bounds().origin;
        let content = window.viewport_size();
        let display_uuid = window
            .display(cx)
            .and_then(|d| d.uuid().ok())
            .map(|u| u.to_string());
        let frame = Self {
            x: f32::from(origin.x),
            y: f32::from(origin.y),
            width: f32::from(content.width),
            height: f32::from(content.height),
            display_uuid,
        };
        frame.is_sane().then_some(frame)
    }

    pub fn is_sane(&self) -> bool {
        self.x.is_finite()
            && self.y.is_finite()
            && self.width.is_finite()
            && self.height.is_finite()
            && self.width >= 200.0
            && self.height >= 200.0
    }
}

pub fn default_window_bounds(spec: WindowFrameSpec, cx: &App) -> (Option<DisplayId>, WindowBounds) {
    (
        None,
        WindowBounds::Windowed(Bounds::centered(None, spec.default_size(), cx)),
    )
}

fn rect_overlap_area(a: (f32, f32, f32, f32), b: (f32, f32, f32, f32)) -> f32 {
    let x0 = a.0.max(b.0);
    let y0 = a.1.max(b.1);
    let x1 = (a.0 + a.2).min(b.0 + b.2);
    let y1 = (a.1 + a.3).min(b.1 + b.3);
    (x1 - x0).max(0.0) * (y1 - y0).max(0.0)
}

fn display_visible_rect(display: &dyn PlatformDisplay) -> Option<(f32, f32, f32, f32)> {
    let vis = display.visible_bounds();
    let (vx, vy, vw, vh) = (
        f32::from(vis.origin.x),
        f32::from(vis.origin.y),
        f32::from(vis.size.width),
        f32::from(vis.size.height),
    );
    (vx.is_finite()
        && vy.is_finite()
        && vw.is_finite()
        && vh.is_finite()
        && vw >= 200.0
        && vh >= 200.0)
        .then_some((vx, vy, vw, vh))
}

pub fn load_clamped_window_bounds(
    data_dir: &Path,
    spec: WindowFrameSpec,
    cx: &App,
) -> (Option<DisplayId>, WindowBounds) {
    let path = data_dir.join(spec.filename);
    if reject_symlink_path(&path).is_err() {
        return default_window_bounds(spec, cx);
    }
    let Ok(raw) = fs::read(&path) else {
        return default_window_bounds(spec, cx);
    };
    let Ok(saved) = serde_json::from_slice::<PersistedWindowFrame>(&raw) else {
        return default_window_bounds(spec, cx);
    };
    if !saved.is_sane() {
        return default_window_bounds(spec, cx);
    }

    let displays = cx.displays();
    let saved_rect = (saved.x, saved.y, saved.width, saved.height);
    let target_display = if let Some(ref want_uuid) = saved.display_uuid {
        displays
            .iter()
            .find(|d| d.uuid().ok().map(|u| u.to_string()).as_deref() == Some(want_uuid.as_str()))
            .cloned()
    } else {
        cx.primary_display()
            .filter(|d| {
                display_visible_rect(d.as_ref())
                    .is_some_and(|r| rect_overlap_area(saved_rect, r) > 0.0)
            })
            .or_else(|| {
                displays
                    .iter()
                    .max_by(|a, b| {
                        let oa = display_visible_rect(a.as_ref())
                            .map_or(0.0, |r| rect_overlap_area(saved_rect, r));
                        let ob = display_visible_rect(b.as_ref())
                            .map_or(0.0, |r| rect_overlap_area(saved_rect, r));
                        oa.total_cmp(&ob)
                    })
                    .filter(|d| {
                        display_visible_rect(d.as_ref())
                            .is_some_and(|r| rect_overlap_area(saved_rect, r) > 0.0)
                    })
                    .cloned()
            })
    };
    let Some(display) = target_display else {
        return default_window_bounds(spec, cx);
    };
    let Some((vx, vy, vw, vh)) = display_visible_rect(display.as_ref()) else {
        return default_window_bounds(spec, cx);
    };
    if saved.display_uuid.is_some() && rect_overlap_area(saved_rect, (vx, vy, vw, vh)) <= 0.0 {
        return default_window_bounds(spec, cx);
    }
    let chrome_h = if cloak_platform::PlatformCapabilities::current().transparent_titlebar {
        MACOS_TITLEBAR_CHROME_H
    } else {
        0.0
    };
    let min_w = spec.min_width.min(vw);
    let min_h = spec.min_height.min(vh);
    let max_content_h = (vh - chrome_h).max(min_h).min(vh);
    let w = saved.width.max(min_w).min(vw);
    let h = saved.height.max(min_h).min(max_content_h);
    let outer_h = (h + chrome_h).min(vh);
    let max_x = (vx + vw - w).max(vx);
    let max_y = (vy + vh - outer_h).max(vy);
    let x = saved.x.clamp(vx, max_x);
    let y = saved.y.clamp(vy, max_y);
    (
        Some(display.id()),
        WindowBounds::Windowed(Bounds::new(point(px(x), px(y)), size(px(w), px(h)))),
    )
}

pub fn save_window_frame_atomic(
    data_dir: &Path,
    spec: WindowFrameSpec,
    frame: &PersistedWindowFrame,
) -> bool {
    if !frame.is_sane() {
        return false;
    }
    let final_path = data_dir.join(spec.filename);
    if reject_symlink_path(&final_path).is_err() {
        return false;
    }
    let Ok(json) = serde_json::to_vec_pretty(frame) else {
        return false;
    };
    if fs::create_dir_all(data_dir).is_err() {
        return false;
    }
    let seq = WINDOW_FRAME_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp_path = data_dir.join(format!(
        "{}.tmp.{}.{seq}",
        spec.filename,
        std::process::id()
    ));
    let mut opts = OpenOptions::new();
    opts.create_new(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        opts.mode(0o600);
    }
    let write_ok = opts.open(&tmp_path).and_then(|mut f| {
        f.write_all(&json)?;
        f.sync_all()
    });
    if write_ok.is_err() {
        let _ = fs::remove_file(&tmp_path);
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let _ = fs::set_permissions(&tmp_path, fs::Permissions::from_mode(0o600));
    }
    if fs::rename(&tmp_path, &final_path).is_err() {
        let _ = fs::remove_file(&final_path);
        if fs::rename(&tmp_path, &final_path).is_err() {
            let _ = fs::remove_file(&tmp_path);
            return false;
        }
    }
    true
}

pub fn persist_window_frame_if_changed(
    data_dir: &Path,
    spec: WindowFrameSpec,
    frame: &PersistedWindowFrame,
    last_saved: &Mutex<Option<PersistedWindowFrame>>,
) {
    let Ok(mut guard) = last_saved.lock() else {
        return;
    };
    if guard.as_ref() == Some(frame) {
        return;
    }
    if save_window_frame_atomic(data_dir, spec, frame) {
        *guard = Some(frame.clone());
    }
}

/// Attaches debounced resize/move persistence plus quit/close flushes without registering
/// `window.on_window_should_close` (so callers like Pop-Out Chat can keep their own close hook).
/// Store the returned subscriptions on the view so they are dropped when the window closes.
pub fn attach_window_frame_debounced_quit<V: 'static>(
    data_dir: std::path::PathBuf,
    spec: WindowFrameSpec,
    window: &mut Window,
    cx: &mut Context<V>,
) -> Vec<Subscription> {
    attach_frame_observers(data_dir, spec, false, window, cx)
}

/// Attaches debounced resize/move persistence plus close/quit flushes for a managed window.
pub fn attach_window_frame_persistence<V: 'static>(
    entity: &Entity<V>,
    data_dir: std::path::PathBuf,
    spec: WindowFrameSpec,
    window: &mut Window,
    cx: &mut App,
) {
    let subs = entity.update(cx, |_, cx| {
        attach_frame_observers(data_dir, spec, true, window, cx)
    });
    for sub in subs {
        sub.detach();
    }
}

fn attach_frame_observers<V: 'static>(
    data_dir: std::path::PathBuf,
    spec: WindowFrameSpec,
    register_should_close: bool,
    window: &mut Window,
    cx: &mut Context<V>,
) -> Vec<Subscription> {
    let latest_frame = Arc::new(Mutex::new(PersistedWindowFrame::capture_windowed(
        window, cx,
    )));
    let last_saved = Arc::new(Mutex::new(None::<PersistedWindowFrame>));
    let save_seq = Arc::new(AtomicU64::new(0));

    let dir_obs = data_dir.clone();
    let latest_obs = Arc::clone(&latest_frame);
    let saved_obs = Arc::clone(&last_saved);
    let seq_obs = Arc::clone(&save_seq);
    let bounds_sub = cx.observe_window_bounds(window, move |_, window, cx| {
        if let Some(frame) = PersistedWindowFrame::capture_windowed(window, cx) {
            if let Ok(mut g) = latest_obs.lock() {
                *g = Some(frame.clone());
            }
            let my_seq = seq_obs.fetch_add(1, Ordering::SeqCst) + 1;
            let dir_t = dir_obs.clone();
            let saved_t = Arc::clone(&saved_obs);
            let seq_t = Arc::clone(&seq_obs);
            cx.background_executor()
                .spawn(async move {
                    smol::Timer::after(Duration::from_millis(300)).await;
                    if seq_t.load(Ordering::SeqCst) != my_seq {
                        return;
                    }
                    persist_window_frame_if_changed(&dir_t, spec, &frame, &saved_t);
                })
                .detach();
        }
    });

    if register_should_close {
        let dir_close = data_dir.clone();
        let saved_close = Arc::clone(&last_saved);
        let latest_close = Arc::clone(&latest_frame);
        let seq_close = Arc::clone(&save_seq);
        window.on_window_should_close(cx, move |window, cx| {
            seq_close.fetch_add(1, Ordering::SeqCst);
            let frame = PersistedWindowFrame::capture_windowed(window, cx)
                .or_else(|| latest_close.lock().ok().and_then(|g| g.clone()));
            if let Some(frame) = frame {
                persist_window_frame_if_changed(&dir_close, spec, &frame, &saved_close);
            }
            true
        });
    }

    let latest_settled = Arc::clone(&latest_frame);
    window.on_next_frame(move |window, cx| {
        if let Some(frame) = PersistedWindowFrame::capture_windowed(window, cx)
            && let Ok(mut g) = latest_settled.lock()
        {
            *g = Some(frame);
        }
    });

    let dir_quit = data_dir.clone();
    let latest_quit = Arc::clone(&latest_frame);
    let saved_quit = Arc::clone(&last_saved);
    let seq_quit = Arc::clone(&save_seq);
    let quit_sub = cx.on_app_quit(move |_, _| {
        seq_quit.fetch_add(1, Ordering::SeqCst);
        if let Some(frame) = latest_quit.lock().ok().and_then(|g| g.clone()) {
            persist_window_frame_if_changed(&dir_quit, spec, &frame, &saved_quit);
        }
        async {}
    });

    let win_id = window.window_handle().window_id();
    let close_sub = cx.on_window_closed(move |_, closed_id| {
        if closed_id == win_id {
            save_seq.fetch_add(1, Ordering::SeqCst);
            if let Some(frame) = latest_frame.lock().ok().and_then(|g| g.clone()) {
                persist_window_frame_if_changed(&data_dir, spec, &frame, &last_saved);
            }
        }
    });

    vec![bounds_sub, quit_sub, close_sub]
}
