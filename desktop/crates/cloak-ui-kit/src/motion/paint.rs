//! Retina GPU canvas renderer for [`super::LuminousProgressRing`].

use std::f32::consts::{FRAC_PI_2, PI, TAU};

use gpui_kit::*;

#[derive(Clone, Copy)]
pub(super) struct RingPaintSpec {
    pub diameter: f32,
    pub frac: f32,
    pub completion_t: f32,
    pub indeterminate: bool,
    pub paused: bool,
    pub reduced_motion: bool,
    pub dark: bool,
    pub accent: Hsla,
    pub phase: f32,
}

#[derive(IntoElement)]
pub(super) struct LuminousRingCanvas {
    pub spec: RingPaintSpec,
}

impl RenderOnce for LuminousRingCanvas {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let spec = self.spec;
        canvas(
            |bounds, _, _| bounds,
            move |bounds, _, window, _| paint_luminous_ring(bounds, spec, window),
        )
        .size(px(spec.diameter))
    }
}

#[derive(Clone, Copy)]
struct ArcBrush {
    cx: f32,
    cy: f32,
    radius: f32,
    width: f32,
}

impl ArcBrush {
    fn with_radius(self, radius: f32, width: f32) -> Self {
        Self {
            radius,
            width,
            ..self
        }
    }

    fn stroke(
        self,
        window: &mut Window,
        start_rad: f32,
        sweep_rad: f32,
        color: Hsla,
        steps: usize,
    ) {
        if sweep_rad.abs() < 0.002 || color.a <= 0.002 {
            return;
        }
        let n = steps.max(2);
        let mut pb = PathBuilder::stroke(px(self.width));
        for i in 0..=n {
            let a = start_rad + sweep_rad * (i as f32 / n as f32);
            let p = point(
                px(self.cx + self.radius * a.cos()),
                px(self.cy + self.radius * a.sin()),
            );
            if i == 0 {
                pb.move_to(p);
            } else {
                pb.line_to(p);
            }
        }
        if let Ok(path) = pb.build() {
            window.paint_path(path, color);
        }
    }
}

fn lerp_hsla(a: Hsla, b: Hsla, t: f32) -> Hsla {
    let u = t.clamp(0.0, 1.0);
    Hsla {
        h: a.h + (b.h - a.h) * u,
        s: a.s + (b.s - a.s) * u,
        l: a.l + (b.l - a.l) * u,
        a: a.a + (b.a - a.a) * u,
    }
}

fn paint_disc(window: &mut Window, cx: f32, cy: f32, radius: f32, color: Hsla) {
    if radius <= 0.1 || color.a <= 0.002 {
        return;
    }
    let b = Bounds::new(
        point(px(cx - radius), px(cy - radius)),
        size(px(radius * 2.0), px(radius * 2.0)),
    );
    window.paint_quad(fill(b, color).corner_radii(px(radius)));
}

fn paint_luminous_ring(bounds: Bounds<Pixels>, spec: RingPaintSpec, window: &mut Window) {
    let side = f32::from(bounds.size.width.min(bounds.size.height));
    if !side.is_finite() || side <= 4.0 {
        return;
    }
    let cx = f32::from(bounds.origin.x) + f32::from(bounds.size.width) * 0.5;
    let cy = f32::from(bounds.origin.y) + f32::from(bounds.size.height) * 0.5;
    let r = side * 0.365;
    let r_outer = side * 0.435;
    let stroke_w = (side * 0.030).clamp(2.2, 5.2);
    let scale = side / 164.0;
    let brush = ArcBrush {
        cx,
        cy,
        radius: r,
        width: stroke_w,
    };

    // 1. Subtle outer hairline halo ring + recessed track groove.
    let ink = Hsla::from(rgb(if spec.dark { 0xFFFFFF } else { 0x0B1020 }));
    brush.with_radius(r_outer, 1.0).stroke(
        window,
        0.0,
        TAU,
        ink.opacity(if spec.dark { 0.055 } else { 0.065 }),
        64,
    );
    brush.stroke(
        window,
        0.0,
        TAU,
        ink.opacity(if spec.dark { 0.085 } else { 0.10 }),
        64,
    );

    let done_t = spec.completion_t.clamp(0.0, 1.0);
    let plume_strength = if spec.reduced_motion {
        0.0
    } else if spec.paused {
        0.22 * (1.0 - done_t)
    } else {
        (1.0 - done_t).clamp(0.0, 1.0)
    };

    let (start_rad, sweep_rad) = if spec.indeterminate {
        let spin = if spec.reduced_motion {
            0.0
        } else {
            spec.phase * TAU
        };
        (-FRAC_PI_2 + spin, TAU * 0.28)
    } else {
        (-FRAC_PI_2, TAU * spec.frac.clamp(0.0, 1.0))
    };

    if sweep_rad > 0.008 {
        paint_active_arc(
            window,
            brush,
            spec,
            scale,
            plume_strength,
            start_rad,
            sweep_rad,
        );
    }

    if spec.completion_t > 0.02 {
        paint_completion_badge(window, cx, cy, side, scale, spec);
    }
}

fn paint_active_arc(
    window: &mut Window,
    brush: ArcBrush,
    spec: RingPaintSpec,
    scale: f32,
    plume_strength: f32,
    start_rad: f32,
    sweep_rad: f32,
) {
    let (cx, cy, r, stroke_w) = (brush.cx, brush.cy, brush.radius, brush.width);
    let base_col = spec.accent;
    let deep_col = Hsla {
        l: (base_col.l * 0.82).clamp(0.18, 0.72),
        ..base_col
    };
    let bright_col = Hsla {
        s: (base_col.s * 0.92).min(1.0),
        l: (base_col.l + 0.24).min(0.92),
        ..base_col
    };
    let white_hot = Hsla::from(rgb(0xF6FAFF));
    let bloom_scale = if spec.dark { 1.0 } else { 0.65 };

    // Subtle satin-glass ambient cobalt aura behind the active ring.
    paint_disc(
        window,
        cx,
        cy,
        r * 1.18,
        base_col.opacity(0.045 * bloom_scale),
    );

    // 2. Layered GPU bloom behind the swept arc.
    let arc_steps = ((sweep_rad / TAU) * 56.0).ceil().clamp(8.0, 64.0) as usize;
    brush.with_radius(r, stroke_w * 3.2).stroke(
        window,
        start_rad,
        sweep_rad,
        base_col.opacity(0.10 * bloom_scale),
        arc_steps,
    );
    brush.with_radius(r, stroke_w * 2.0).stroke(
        window,
        start_rad,
        sweep_rad,
        base_col.opacity(0.20 * bloom_scale),
        arc_steps,
    );
    brush.with_radius(r, stroke_w * 1.32).stroke(
        window,
        start_rad,
        sweep_rad,
        bright_col.opacity(0.32 * bloom_scale),
        arc_steps,
    );

    // 3. Smoothly shaded cobalt -> ice-white core arc.
    let segs = ((sweep_rad / TAU) * 44.0).ceil().clamp(4.0, 48.0) as usize;
    let seg_step = sweep_rad / segs as f32;
    for i in 0..segs {
        let u = (i as f32 + 0.5) / segs as f32;
        let tail_col = lerp_hsla(deep_col, base_col, (u * 1.15).min(1.0));
        let col = if plume_strength > 0.02 && u > 0.78 {
            let tip_u = ((u - 0.78) / 0.22).clamp(0.0, 1.0);
            lerp_hsla(tail_col, white_hot, tip_u * tip_u * 0.85 * plume_strength)
        } else {
            tail_col
        };
        brush.stroke(
            window,
            start_rad + seg_step * i as f32,
            seg_step * 1.08,
            col,
            2,
        );
    }

    // Subtle bright 12-o'clock anchor dot while progressing.
    if !spec.indeterminate && plume_strength > 0.05 && spec.frac < 0.995 {
        paint_disc(
            window,
            cx + r * start_rad.cos(),
            cy + r * start_rad.sin(),
            stroke_w * 0.55,
            white_hot.opacity(0.75 * plume_strength),
        );
    }

    // 4. Trailing halftone dot-matrix comet plume + incandescent head.
    if plume_strength <= 0.02 {
        return;
    }
    let head_rad = start_rad + sweep_rad;
    let trail_rad = sweep_rad.clamp(0.24, 0.88);

    // Soft outer cobalt comet wake behind the leading head.
    for band in 0..3 {
        let bf = band as f32;
        let wake_r = r + stroke_w * (1.2 + bf * 1.45);
        let wake_len = trail_rad * (0.95 - bf * 0.16);
        let wake_a = (0.14 - bf * 0.04) * plume_strength * bloom_scale;
        brush
            .with_radius(wake_r, stroke_w * (2.4 - bf * 0.4))
            .stroke(
                window,
                head_rad - wake_len,
                wake_len,
                base_col.opacity(wake_a),
                14,
            );
    }

    // Polar halftone dot matrix fanning outward behind head_rad.
    let (cols, rows) = (15usize, 6usize);
    for c in 0..cols {
        let a_norm = c as f32 / (cols - 1) as f32;
        let ang = head_rad - a_norm * trail_rad;
        let ang_env = (1.0 - a_norm).powf(1.55);
        for row in 0..rows {
            let r_norm = row as f32 / (rows - 1) as f32;
            let radial_spread = 0.55 + 0.55 * a_norm;
            let dr = if row == 0 {
                -stroke_w * 0.95
            } else {
                stroke_w * (0.75 + (row as f32) * 0.92 * radial_spread)
            };
            let rad_env = if row == 0 {
                0.52
            } else {
                (1.0 - r_norm * 0.88).powf(1.30)
            };
            let wave = if spec.paused {
                0.72
            } else {
                0.56 + 0.44 * (spec.phase * TAU + c as f32 * 0.62 - row as f32 * 0.85).sin()
            };
            let alpha = plume_strength * ang_env * rad_env * wave * 0.78 * bloom_scale;
            if alpha <= 0.03 {
                continue;
            }
            let px_r = (0.65 + 1.05 * ang_env * rad_env * wave) * scale;
            let dot_col = lerp_hsla(base_col, white_hot, (1.0 - r_norm) * (1.0 - a_norm) * 0.7);
            paint_disc(
                window,
                cx + (r + dr) * ang.cos(),
                cy + (r + dr) * ang.sin(),
                px_r.clamp(0.55, 2.2),
                dot_col.opacity(alpha),
            );
        }
    }

    // Subtle twinkling micro-motes drifting near the leading edge.
    for m in 0..6usize {
        let mf = m as f32;
        let drift = (spec.phase + mf * 0.167).fract();
        let ang = head_rad - (0.06 + drift * 0.52) * trail_rad;
        let side_sign = if m % 2 == 0 { 1.0 } else { -1.0 };
        let radial_off = side_sign * stroke_w * (1.2 + drift * 3.1 + (mf % 3.0) * 0.5);
        let mote_a = (drift * PI).sin().max(0.0) * plume_strength * 0.65 * bloom_scale;
        paint_disc(
            window,
            cx + (r + radial_off) * ang.cos(),
            cy + (r + radial_off) * ang.sin(),
            (1.1 * scale).clamp(0.7, 1.8),
            white_hot.opacity(mote_a),
        );
    }

    // White-hot incandescent comet head.
    let (hx, hy) = (cx + r * head_rad.cos(), cy + r * head_rad.sin());
    paint_disc(
        window,
        hx,
        hy,
        stroke_w * 3.1,
        base_col.opacity(0.24 * plume_strength * bloom_scale),
    );
    paint_disc(
        window,
        hx,
        hy,
        stroke_w * 1.75,
        bright_col.opacity(0.62 * plume_strength),
    );
    paint_disc(
        window,
        hx,
        hy,
        stroke_w * 1.02,
        white_hot.opacity(0.98 * plume_strength),
    );
}

fn paint_completion_badge(
    window: &mut Window,
    cx: f32,
    cy: f32,
    side: f32,
    scale: f32,
    spec: RingPaintSpec,
) {
    let alpha = spec.completion_t.clamp(0.0, 1.0);
    // Allow physical spring overshoot (> 1.0) on badge radius for Apple-like settle.
    let badge_r = side * 0.145 * (0.55 + 0.45 * spec.completion_t.max(0.0));
    let badge_fill = Hsla {
        l: if spec.dark { 0.34 } else { 0.48 },
        s: (spec.accent.s * 0.78).min(1.0),
        a: (if spec.dark { 0.48 } else { 0.18 }) * alpha,
        ..spec.accent
    };
    let badge_rim = Hsla {
        l: if spec.dark { 0.72 } else { 0.52 },
        a: 0.92 * alpha,
        ..spec.accent
    };
    paint_disc(
        window,
        cx,
        cy,
        badge_r * 1.32,
        spec.accent.opacity(0.22 * alpha),
    );
    paint_disc(window, cx, cy, badge_r, badge_fill);
    ArcBrush {
        cx,
        cy,
        radius: badge_r,
        width: (1.4 * scale).max(1.0),
    }
    .stroke(window, 0.0, TAU, badge_rim, 40);

    let draw_t = ((spec.completion_t - 0.16) / 0.74).clamp(0.0, 1.0);
    if draw_t <= 0.01 {
        return;
    }
    let p0 = point(px(cx - badge_r * 0.34), px(cy + badge_r * 0.02));
    let p1 = point(px(cx - badge_r * 0.08), px(cy + badge_r * 0.28));
    let p2 = point(px(cx + badge_r * 0.36), px(cy - badge_r * 0.24));
    let check_col = if spec.dark {
        Hsla::from(rgb(0xFFFFFF)).opacity(alpha)
    } else {
        spec.accent.opacity(alpha)
    };
    let mut pb = PathBuilder::stroke(px((2.3 * scale).clamp(1.6, 3.4)));
    pb.move_to(p0);
    if draw_t < 0.42 {
        let u = draw_t / 0.42;
        pb.line_to(point(
            px(f32::from(p0.x) + (f32::from(p1.x) - f32::from(p0.x)) * u),
            px(f32::from(p0.y) + (f32::from(p1.y) - f32::from(p0.y)) * u),
        ));
    } else {
        let u = ((draw_t - 0.42) / 0.58).clamp(0.0, 1.0);
        pb.line_to(p1);
        pb.line_to(point(
            px(f32::from(p1.x) + (f32::from(p2.x) - f32::from(p1.x)) * u),
            px(f32::from(p1.y) + (f32::from(p2.y) - f32::from(p1.y)) * u),
        ));
    }
    if let Ok(path) = pb.build() {
        window.paint_path(path, check_col);
    }
}
