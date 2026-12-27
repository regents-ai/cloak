//! A single live control. Draw the waveform with GPUI's GPU gradient shader.
//! Only the blue input responds to mic levels. The mirrored crown tracks playback.
use super::*;
use cloak_ui_kit::BrandMark;
use std::f32::consts::TAU;

#[derive(IntoElement, Clone, Copy)]
struct VoiceCrown {
    energy: f32,
    pitch: f32,
    output: bool,
    phase: f32,
}

impl RenderOnce for VoiceCrown {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        canvas(
            |_, _, _| (),
            move |bounds, _, w, _| {
                let mid = bounds.center();
                let direction = if self.output { -1. } else { 1. };
                let phase = self.phase * TAU;
                let (a, b) = if self.output {
                    (0xff91cf, 0x8855ff)
                } else {
                    (0x44e8ff, 0x1765ff)
                };
                let energy = if self.output {
                    0.58 + 0.18 * (phase * 3.).sin() + 0.13 * (phase * 7.).cos()
                } else {
                    self.energy
                };
                let step = 0.46 + self.pitch * 0.34;
                // Paired strokes share a phase, so changes radiate from the mic.
                for i in 0..18 {
                    let x = i as f32;
                    let envelope = (1. - x / 18.).powf(0.7);
                    let pulse = 0.5 + 0.5 * (phase * 2. - x * step).cos();
                    let ripple = (phase * 3. + x * 1.1).sin().abs();
                    let h = 3. + envelope * (3. + energy * (20. * pulse + 13. * ripple));
                    let color = linear_gradient(
                        direction * 160.,
                        linear_color_stop(rgb(a).alpha(0.20 + 0.78 * envelope), 0.),
                        linear_color_stop(rgb(b).alpha(0.12 + 0.86 * envelope), 1.),
                    );
                    for side in [-1., 1.] {
                        let center = point(mid.x + px(side * (42. + x * 5.)), mid.y);
                        let rect = Bounds::centered_at(center, size(px(3.), px(h)));
                        w.paint_quad(fill(rect, color).corner_radii(px(1.5)));
                    }
                }
                let halo = 68. + 7. * energy;
                for (radius, alpha) in [(halo + 4., 0.06), (halo, 0.16)] {
                    let rect = Bounds::centered_at(mid, size(px(radius), px(radius)));
                    w.paint_quad(fill(rect, rgb(b).alpha(alpha)).corner_radii(px(radius / 2.)));
                }
            },
        )
        .w(px(264.))
        .h(px(80.))
    }
}

pub(super) fn control(
    button: Button,
    active: bool,
    level: u8,
    pitch: f32,
    output: bool,
    ring: Option<AnyElement>,
    cx: &App,
) -> AnyElement {
    let still = cx.reduce_motion();
    let signal = VoiceCrown {
        energy: if still { 0. } else { f32::from(level) / 5. },
        pitch,
        output,
        phase: 0.,
    };
    let field = if active && !still && (level > 0 || output) {
        signal
            .with_animation(
                "voice-crown-wave",
                Animation::new(Duration::from_millis(1850))
                    .repeat()
                    .with_max_fps(30.),
                |mut s, t| {
                    s.phase = t;
                    s
                },
            )
            .into_any_element()
    } else {
        signal.into_any_element()
    };
    let white = rgb(0xffffff).into();
    let glyph = if output {
        let cells = std::array::from_fn(|i| {
            let (x, y) = BrandMark::CROWN_13_BLOCKS[i];
            x + 5 * (3 - y)
        });
        BrandMark::product_mark(cells, 34., white).into_any_element()
    } else if active {
        BrandMark::crown(34., white).into_any_element()
    } else {
        BrandMark::icon(LucideIcon::Mic, 28.)
            .text_color(white)
            .into_any_element()
    };
    h_flex()
        .w_full()
        .justify_center()
        .flex_shrink_0()
        .child(
            h_flex()
                .relative()
                .justify_center()
                .w(px(264.))
                .h(px(80.))
                .child(div().absolute().inset_0().child(field))
                .child(
                    button
                        .primary()
                        .size(px(62.))
                        .rounded(px(31.))
                        .p_0()
                        .when(output, |b| b.bg(rgb(0x8350dc)))
                        .child(glyph),
                )
                .children(ring.map(|cue| div().absolute().size(px(62.)).child(cue))),
        )
        .into_any_element()
}
