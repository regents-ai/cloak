//! The two enums correspond to setting() and material() in cards.wgsl.
//! The three bespoke scenes shade the complete mark in a single function.

use super::gpu::{self, Artwork};
use crate::ThemeTokens;
use gpui_kit::*;
use image::{Frame, GrayImage, RgbaImage};
use std::sync::Arc;
use std::time::{Duration, Instant};

#[derive(Clone, Copy)]
#[repr(u8)]
pub(super) enum Scene {
    Silicon = 0,
    Iris = 1,
    Junction = 2,
    Water = 3,
    Fractal = 4,
    Veil = 5,
    Falling = 6,
    Terminal = 7,
    Metronome = 8,
    Vault = 9,
    Dial = 10,
    Bars = 11,
    Gate = 12,
    Eclipse = 13,
    Portal = 14,
    Lattice = 15,
    Constellation = 16,
    Strata = 17,
    Cloud = 18,
    Fireballs = 19,
    Twins = 20,
    Plaits = 21,
    Shell = 22,
    Horizon = 23,
    Hive = 24,
    Flower = 25,
    Ticket = 26,
    Orchard = 27,
    Focus = 28,
    Peaks = 29,
    Helix = 30,
    Pages = 31,
    Pool = 32,
}

#[derive(Clone, Copy)]
#[repr(u8)]
pub(super) enum Finish {
    Scan = 0,
    Prism = 1,
    Split = 2,
    Gold = 3,
    Drift = 4,
    Pulse = 5,
    Silk = 6,
    Pixel = 7,
    Arc = 8,
    Wave = 9,
    Ember = 10,
    Pearl = 11,
}

struct Panel {
    image: Arc<RenderImage>,
    scale: Size<f32>,
    playback: Option<Task<()>>,
    _visibility: Subscription,
}

impl Panel {
    fn new(
        motion: (Scene, Finish),
        accent: Rgba,
        ink: GrayImage,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let dark = ThemeTokens::of(cx).dark;
        let still = cx.reduce_motion();
        let (scene, finish) = motion;
        let mut params = [
            0.,
            scene as u8 as f32,
            f32::from(!dark),
            gpu::SIDE as f32,
            accent.r,
            accent.g,
            accent.b,
            finish as u8 as f32,
        ];

        // Paint the real mark while the pipeline warms up, or indefinitely
        // on a machine with no suitable graphics adapter.
        let (w, h) = ink.dimensions();
        let scale = (0.735 / w as f32).min(0.613 / h as f32);
        let tint = if dark {
            accent
        } else {
            accent.blend(rgb(0x121322).alpha(0.37))
        };
        let raw = RgbaImage::from_fn(w, h, |x, y| {
            image::Rgba([
                (tint.b * 255.) as u8,
                (tint.g * 255.) as u8,
                (tint.r * 255.) as u8,
                ink.get_pixel(x, y)[0],
            ])
        });
        let image = Arc::new(RenderImage::new(vec![Frame::new(raw)]));
        cx.on_release(|panel, cx| cx.drop_image(panel.image.clone(), None))
            .detach();

        // Each panel owns one cancellable task and one frame at a time.
        // Changing the face, theme or motion preference releases the old panel.
        let playback = cx.spawn(async move |weak, cx| {
            let mut art = Artwork::Ink(ink);
            let mut start = None;
            loop {
                let now = Instant::now();
                let elapsed = now.duration_since(start.unwrap_or(now)).as_secs_f32();
                params[0] = if still { 1.25 } else { elapsed.min(5.) };
                let Some((next, frame)) = gpu::draw(art, params).await else {
                    break;
                };
                art = next;
                let presented = weak.update(cx, |panel, cx| {
                    let old = std::mem::replace(&mut panel.image, Arc::new(frame));
                    cx.drop_image(old, None);
                    panel.scale = size(1., 1.);
                    cx.notify();
                });
                if presented.is_err() || still || elapsed >= 5. {
                    break;
                }
                start.get_or_insert_with(Instant::now);
                let delay = Duration::from_millis(34).saturating_sub(now.elapsed());
                cx.background_executor().timer(delay).await;
            }
        });
        let visibility = cx.observe_window_visibility(window, |panel, visibility, _, _| {
            if !visibility.is_visible() {
                panel.playback.take();
            }
        });
        Self {
            image,
            scale: size(w as f32 * scale, h as f32 * scale),
            playback: Some(playback),
            _visibility: visibility,
        }
    }
}

pub(super) fn panel(
    motion: (Scene, Finish),
    color: u32,
    mask: impl FnOnce(&App) -> GrayImage + 'static,
) -> impl IntoElement {
    canvas(
        move |bounds, window, cx| {
            if !bounds.intersects(&window.content_mask().bounds) {
                return None;
            }
            let (scene, finish) = motion;
            let key = format!(
                "value-art-{}-{}-{}-{}",
                scene as u8,
                finish as u8,
                ThemeTokens::of(cx).dark,
                cx.reduce_motion()
            );
            Some(window.use_keyed_state(key, cx, |window, cx| {
                Panel::new(motion, rgb(color), mask(cx), window, cx)
            }))
        },
        |bounds, state, window, cx| {
            if let Some(state) = state {
                let panel = state.read(cx);
                let side = bounds.size.width;
                let image_size = size(side * panel.scale.width, side * panel.scale.height);
                let target = Bounds::centered_at(bounds.center(), image_size);
                let _ = window.paint_image(
                    target,
                    target,
                    Corners::default(),
                    panel.image.clone(),
                    0,
                    false,
                );
            }
        },
    )
    .size_full()
}
