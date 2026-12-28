//! Two flowing surfaces project onto the same 80-point field. During assembly each
//! stream moves its samples to its own pieces, then hands off to the crisp contours.
use super::{Duet, HOLD};
use image::{GrayImage, RgbaImage};
use std::f32::consts::{PI, TAU};
use std::sync::OnceLock;
use std::time::Instant;

const SIDE: usize = 80;
const TILE: usize = 128;
const SEGMENTS: usize = 96;
const RAYS: usize = 54;

fn smooth(t: f32) -> f32 {
    let v = t.clamp(0., 1.);
    v * v * (3. - 2. * v)
}

#[derive(Default)]
struct Piece {
    samples: Vec<(f32, f32, u8, bool)>,
    delay: f32,
    shade: [f32; 2],
}

struct Shape {
    tile: usize,
    pieces: [Piece; 13],
}

impl Shape {
    fn new(tile: usize) -> Self {
        // The high nibble identifies a piece (1–7 blue, 8–13 violet).
        // Four bits of edge coverage keep the 2x silhouettes antialiased.
        static ATLAS: OnceLock<GrayImage> = OnceLock::new();
        let image = ATLAS.get_or_init(|| {
            image::load_from_memory(include_bytes!("../../assets/duet.png"))
                .expect("embedded voice marks")
                .into_luma8()
        });
        let mut pieces: [Piece; 13] = Default::default();
        let stride = image.width() as usize;
        let origin = (tile / 10 * stride + tile % 10) * TILE;
        for y in 0..TILE {
            let row = origin + y * stride;
            for (x, &ink) in image.as_raw()[row..row + TILE].iter().enumerate() {
                if ink != 0 {
                    pieces[(ink >> 4) as usize - 1].samples.push((
                        (x as f32 - 63.5) * 0.5,
                        (y as f32 - 63.5) * 0.5,
                        (ink & 15) * 17,
                        y == 0 || image.as_raw()[row + x - stride] >> 4 != ink >> 4,
                    ));
                }
            }
        }
        for piece in &mut pieces {
            let (mut lo, mut hi) = (64_f32, -64_f32);
            let mut order = 0.;
            for &(x, y, ..) in &piece.samples {
                let gradient = x * 0.55 + y;
                lo = lo.min(gradient);
                hi = hi.max(gradient);
                order += x * 0.0028 + y * 0.0016;
            }
            piece.shade = [lo, 1. / (hi - lo).max(1.)];
            piece.delay = (0.075 + order / piece.samples.len() as f32).clamp(0., 0.16);
        }
        Self { tile, pieces }
    }

    fn draw(
        &self,
        frame: &mut RgbaImage,
        amount: f32,
        phase: f32,
        energy: f32,
        dark: bool,
        sweep: f32,
    ) {
        // BGRA. The original Claude burst uses warm amber and rose.
        let colors = match self.tile {
            1 => [[90., 162., 253.], [129., 103., 245.]],
            3 => [[255., 143., 108.], [245., 116., 164.]],
            4 => [[232., 186., 139.], [229., 147., 186.]],
            _ => [[251., 173., 62.], [250., 135., 173.]],
        };
        let shimmer = 0.22 * (sweep * PI).sin();
        let center = (sweep - 0.5) * 94.;
        for (i, part) in self.pieces.iter().enumerate() {
            let reveal = smooth(((amount - part.delay) / 0.84 - 0.64) / 0.36);
            if reveal == 0. {
                continue;
            }
            let pigment = colors[usize::from(i >= 7)];
            let wave = (i as f32 * 0.65 - phase * 5.).sin();
            let base = if dark { 1.05 } else { 0.86 } + 0.08 * wave + 0.08 * energy;
            for &(x, y, coverage, rim) in &part.samples {
                let ramp = (x * 0.55 + y - part.shade[0]) * part.shade[1];
                let glint = shimmer * (1. - smooth((x + 0.36 * y - center).abs() / 14.));
                let light = 0.52 * (1. - smooth(ramp * 2.2)) + glint + 0.22 * f32::from(rim);
                let shade = base - 0.37 * ramp;
                let color = pigment.map(|c| light * 255. + (1. - light) * shade * c);
                let p = frame.get_pixel_mut((79.5 + x * 2.) as u32, (79.5 + y * 2.) as u32);
                over(&mut p.0, color, f32::from(coverage) * reveal);
            }
        }
    }
}

#[derive(Default)]
pub(super) struct Field {
    last: Option<Instant>,
    phase: f32,
    energy: f32,
    turn: f32,
    shape: Option<Shape>,
    assembly: f32,
}

impl Field {
    pub(super) fn draw(&mut self, input: Duet, now: Instant) -> RgbaImage {
        let elapsed = self
            .last
            .replace(now)
            .map_or(0., |t| now.duration_since(t).as_secs_f32());
        let dt = elapsed.min(0.1);
        let cue = input
            .cue
            .filter(|c| now.saturating_duration_since(c.at) < HOLD);
        let wanted = cue.map(|c| c.tile);
        let changed = self.shape.as_ref().map(|s| s.tile) != wanted;
        // A correction redirects the two streams without snapping between logos.
        if changed {
            self.assembly = (self.assembly - elapsed / 0.16).max(0.);
            if input.still || self.assembly == 0. {
                self.shape = wanted.map(Shape::new);
            }
        }
        let mut returning = changed;
        if input.still {
            self.turn = f32::from(input.speaking);
            self.assembly = f32::from(wanted.is_some());
        } else {
            self.phase += dt * TAU / 15.;
            self.turn += (f32::from(input.speaking) - self.turn) * (dt * 5.).min(1.);
            let level = if input.speaking {
                0.52 + 0.21 * (self.phase * 18.).sin() + 0.12 * (self.phase * 32.).cos()
            } else {
                input.level
            };
            self.energy += (level - self.energy) * (dt * 10.).min(1.);
            if !changed && let Some(cue) = cue {
                let left = HOLD
                    .saturating_sub(now.saturating_duration_since(cue.at))
                    .as_secs_f32();
                // In a quick list, start unravelling just before the next name.
                let mut rise = 0.42_f32;
                let mut exit = left / 0.48;
                if let Some(next) = input.next {
                    let interval = (next - cue.at).as_secs_f32();
                    rise = rise.min(interval * 0.4);
                    let until_next = next.saturating_duration_since(now).as_secs_f32();
                    exit = exit.min(until_next / 0.19_f32.min(interval * 0.25));
                }
                returning = exit < 1.;
                self.assembly = (self.assembly + elapsed / rise).min(1.).min(exit);
            }
        }
        let amount = smooth(self.assembly);
        let mut frame = RgbaImage::new(160, 160);
        if amount < 1. {
            for role in [1, 0] {
                self.stream(&mut frame, role, amount, returning, input);
            }
        }
        if amount > 0.
            && let Some(shape) = &self.shape
        {
            let sweep = cue.filter(|_| !input.still && !changed).map_or(0., |c| {
                ((now.saturating_duration_since(c.at).as_secs_f32() - 0.45) / 0.88).clamp(0., 1.)
            });
            shape.draw(
                &mut frame,
                amount,
                self.phase,
                self.energy,
                input.dark,
                sweep,
            );
        }
        frame
    }

    fn stream(
        &self,
        frame: &mut RgbaImage,
        role: usize,
        amount: f32,
        returning: bool,
        input: Duet,
    ) {
        let mut density = [0_f32; SIDE * SIDE];
        let a = self.phase;
        let lead = if role == 0 { 1. - self.turn } else { self.turn };
        let spin = -a + 0.14 * (2. * a).sin() - 0.36 * self.turn + 0.47;
        let (sn, cs) = spin.sin_cos();
        let offset = -0.85 + 0.17 * (2. * a).sin() + 0.22 * lead + role as f32 * PI;
        let arc = 1.10 * PI + 0.21 * (2. * a + role as f32).sin();
        let phase = 2. * a + role as f32 * PI;
        let scale = 24.9 + 2.1 * self.energy;
        let width = 0.63 + lead * (0.42 + self.energy * 0.14);
        let count = if role == 0 { 7 } else { 6 };
        let direction = if (role == 0) != returning { 1. } else { -1. };
        for j in 0..SEGMENTS {
            let u = (j as f32 + 0.5) / SEGMENTS as f32;
            let (sy, sx) = (offset + arc * u * (0.79 + 0.21 * u)).sin_cos();
            let belly = (PI * u.powf(0.55)).sin().powf(0.61) * (1. - u).powf(1.25);
            let radius = 0.58 + 0.51 * smooth((u - 0.20) / 0.66) + 0.04 * (7. * u + phase).sin()
                - 0.036 * lead;
            let twist = 0.72 * (5. * u + 2. * a).sin() + u * (0.68 + 1.69 * u) + 2. * a;
            let sway = 0.39 + 0.34 * (phase + 7. * u).sin();
            let depth = 0.13 * (5.2 * u + phase).sin() + 0.075 * lead;
            let pitch = input.pitch;
            for k in 0..RAYS {
                let f = TAU * k as f32 / RAYS as f32 + twist;
                let (s, c) = f.sin_cos();
                let fluting = (0.14 + pitch * 0.06) * (3. * f + 5.6 * u + 2. * a).sin()
                    + 0.11 * (2. * f - 7. * u + phase).cos();
                let tube = 0.61 * width * belly * (1. + fluting);
                let z = tube * s;
                let radial = radius
                    + tube * c * (0.94 + 0.13 * u)
                    + 0.09 * z
                    + 0.04 * (3.2 * f + 7. * u - 2. * a).sin() * (PI * u).sin();
                let shear = z * sway + 0.131 * (f - 8. * u + phase).sin() * belly;
                let dx = (sx * radial - sy * shear) * 1.09;
                let dy = sy * radial + sx * shear;
                let mut x = (cs * dx - sn * dy) * scale;
                let mut y = (sn * dx + cs * dy) * scale;
                let mut weight =
                    belly * (1. - 0.37 * u) * (0.17 + 0.59 * smooth((z + depth + 0.35) / 0.71));
                if let Some(shape) = &self.shape {
                    let slot = (j * RAYS + k) * count;
                    let n = SEGMENTS * RAYS;
                    let piece = &shape.pieces[role * 7 + slot / n];
                    let (tx, ty, ..) = piece.samples[slot % n * piece.samples.len() / n];
                    let mix = ((amount - piece.delay) / 0.84).clamp(0., 1.);
                    let bend = direction * (PI * mix).sin() * 0.23;
                    let (vx, vy) = (tx - x, ty - y);
                    x += vx * mix - vy * bend;
                    y += vy * mix + vx * bend;
                    weight *= 1. - smooth((mix - 0.64) / 0.36);
                }
                let (x, y) = (x + 39.5, y + 39.5);
                if !(0.0..79.).contains(&x) || !(0.0..79.).contains(&y) {
                    continue;
                }
                let base = y as usize * SIDE + x as usize;
                let (fx, fy) = (x.fract(), y.fract());
                density[base] += weight * (1. - fx) * (1. - fy);
                density[base + 1] += weight * fx * (1. - fy);
                density[base + SIDE] += weight * (1. - fx) * fy;
                density[base + SIDE + 1] += weight * fx * fy;
            }
        }
        develop(frame, &density, role, lead, input.dark);
    }
}

// Two samples per point. Concentrated light catches the thin edges of each fold.
fn develop(frame: &mut RgbaImage, density: &[f32], role: usize, lead: f32, dark: bool) {
    let tint = if role == 0 {
        [254., 178., 38.]
    } else {
        [247., 100., 177.]
    };
    for y in 1..159 {
        for x in 1..159 {
            let at = (y - 1) / 2 * SIDE + (x - 1) / 2;
            let (v, u) = if x % 2 == 0 {
                (0.75, 0.25)
            } else {
                (0.25, 0.75)
            };
            let (t, s) = if y % 2 == 0 {
                (0.75, 0.25)
            } else {
                (0.25, 0.75)
            };
            let d = (density[at] * u + density[at + 1] * v) * s
                + (density[at + SIDE] * u + density[at + SIDE + 1] * v) * t;
            if d < 0.003 {
                continue;
            }
            let light = smooth((d - 0.68) * 0.315);
            let bright = if dark { 0.81 } else { 0.60 } + 0.31 * light;
            let alpha = (1. - (-d * 2.7).exp()) * (0.76 + 0.24 * lead);
            let color = tint.map(|ink| ink * bright * (1. - light) + light * 255.);
            let p = frame.get_pixel_mut(x as u32, y as u32);
            over(&mut p.0, color, 255. * alpha);
        }
    }
}

fn over(pixel: &mut [u8; 4], color: [f32; 3], opacity: f32) {
    let kept = f32::from(pixel[3]) * (1. - opacity / 255.);
    let total = opacity + kept;
    for (dst, ink) in pixel.iter_mut().zip(color) {
        *dst = ((f32::from(*dst) * kept + ink * opacity) / total) as u8;
    }
    pixel[3] = total as u8;
}
