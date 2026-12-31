//! Small groups of tiles lift from the voice meter to the changing part of the draft.
//! The text control underneath still owns wrapping, copy, selection and accessibility.
use super::VoiceContours;
use crate::{ThemeTokens, tokens::paint_poly};
use gpui_kit::{component::input::TextareaState, *};
use std::time::Instant;
use unicode_segmentation::UnicodeSegmentation as _;

#[derive(Clone, Copy)]
pub(super) struct Lift {
    start: usize,
    end: usize,
    at: Instant,
}

impl VoiceContours {
    /// Stable prefixes and suffixes should not light up again on a partial correction.
    pub fn revise(&mut self, old: &str, new: &str) {
        if old == new {
            return;
        }
        let start = old
            .graphemes(true)
            .zip(new.graphemes(true))
            .take_while(|(a, b)| a == b)
            .map(|(a, _)| a.len())
            .sum::<usize>();
        let suffix = old[start..]
            .graphemes(true)
            .rev()
            .zip(new[start..].graphemes(true).rev())
            .take_while(|(a, b)| a == b)
            .map(|(a, _)| a.len())
            .sum::<usize>();
        let end = new.len() - suffix;
        if new[start..end].contains(char::is_alphanumeric) {
            self.lift = Some(Lift {
                start,
                end,
                at: Instant::now(),
            });
        } else if start < old.len() {
            self.lift = None;
        }
    }

    pub fn with_dust(
        &self,
        field: Div,
        text: &str,
        editor: Option<&Entity<TextareaState>>,
        meter: (u8, f32),
        cx: &App,
    ) -> Div {
        let accent = ThemeTokens::of(cx).accent;
        let lift = self.lift.filter(|l| l.at.elapsed().as_millis() < 340);
        let text = lift.map(|_| SharedString::from(text.to_owned()));
        let editor = editor.cloned();
        let (level, pitch) = meter;
        let power = f32::from(level) / 5.;
        field.relative().pb(px(24.)).child(
            canvas(
                |_, _, _| (),
                move |b, _, w, cx| {
                    if !b.intersects(&w.content_mask().bounds) || b.size.width < px(8.) {
                        return;
                    }
                    let width = f32::from(b.size.width);
                    let origin = point(b.left(), b.bottom() - px(3.));
                    let step = (width / 180.).max(5.);
                    static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
                    let clock = START.get_or_init(Instant::now).elapsed().as_secs_f32();
                    let crest = |x: f32| {
                        let wave = (x * (0.037 + 0.014 * pitch) - clock * 5.).sin()
                            + 0.6 * (x * 0.085 + clock * 3.).cos();
                        let envelope = (1. - 0.6 * (2. * x / width - 1.).powi(2)).max(0.);
                        (power * envelope * (2.55 + wave)).round() as i32
                    };
                    let mut x = step / 2.;
                    while x < width - 1.5 {
                        let n = crest(x);
                        for row in 0..=n {
                            let p = origin + point(px(x - 1.5), px(-1.5 - row as f32 * 4.));
                            let ink = accent.opacity(0.28 + 0.16 * n as f32);
                            w.paint_quad(
                                fill(Bounds::new(p, size(px(3.), px(3.))), ink)
                                    .corner_radii(px(0.85)),
                            );
                        }
                        x += step;
                    }
                    let (Some(lift), Some(text)) = (lift, text) else {
                        return;
                    };
                    let age = lift.at.elapsed().as_secs_f32();
                    if age > 0.34 {
                        return;
                    }
                    let targets = lift.targets(&text, editor.as_ref(), b, w, cx);
                    for (i, to) in targets.into_iter().enumerate() {
                        let run = f32::from(to.x - origin.x);
                        let direction = if run < width / 2. { 1. } else { -1. };
                        for side in [-1., 1.] {
                            let t = ((age - 0.004 * i as f32 - 0.012 * side) / 0.27).clamp(0., 1.);
                            if t <= 0. || t >= 1. {
                                continue;
                            }
                            let column = ((run + direction * (23. + side * 12.)) / step).floor();
                            let x = ((column + 0.5) * step).clamp(2., width - 2.);
                            let from = origin + point(px(x), px(-4. * crest(x) as f32));
                            let p = from
                                + (to - from) * (1. - (1. - t).powi(2))
                                + point(px(4. * side), px(-5.)) * (t * std::f32::consts::PI).sin();
                            let (s, c) = (t * std::f32::consts::FRAC_PI_2).sin_cos();
                            let r = px(1.85 - t);
                            let a = point(r * c, r * s);
                            let d = point(-r * s, r * c);
                            paint_poly(
                                w,
                                &[p - a - d, p + a - d, p + a + d, p - a + d],
                                accent.opacity(1. - t * t),
                            );
                        }
                    }
                    if w.is_visible() {
                        w.request_animation_frame();
                    }
                },
            )
            .absolute()
            .inset_0(),
        )
    }
}

// The editor already has exact window coordinates. For selectable text, use
// GPUI's same font, wrapping width and line height, including hard line breaks.
impl Lift {
    fn targets(
        self,
        text: &SharedString,
        editor: Option<&Entity<TextareaState>>,
        b: Bounds<Pixels>,
        w: &mut Window,
        cx: &App,
    ) -> Vec<Point<Pixels>> {
        let Some(changed) = text.get(self.start..self.end) else {
            return Vec::new();
        };
        let line_height = w.line_height();
        let style = w.text_style();
        let font = style.font_size.to_pixels(w.rem_size());
        let lines = if editor.is_none() {
            w.text_system()
                .shape_text(
                    text.clone(),
                    font,
                    &[style.to_run(text.len())],
                    Some(b.size.width),
                    None,
                )
                .ok()
        } else {
            None
        };
        let target = |index: usize, len: usize| {
            if let Some(editor) = editor {
                let input = editor.read(cx);
                return input
                    .range_to_bounds(&(index..index + len))
                    .map(|r| r.center());
            }
            let mut start = 0;
            let mut pos = b.origin;
            for line in lines.as_ref()? {
                if index < start + line.len() {
                    let offset = index - start;
                    let p = line.position_for_index(offset, line_height)?;
                    let q = line.position_for_index(offset + len, line_height)?;
                    let dx = if q.y == p.y {
                        (q.x - p.x) / 2.
                    } else {
                        font * 0.25
                    };
                    return Some(pos + p + point(dx, line_height * 0.55));
                }
                start += line.len() + 1;
                pos.y += line.size(line_height).height;
            }
            None
        };

        changed
            .grapheme_indices(true)
            .rev()
            .filter(|(_, g)| g.contains(char::is_alphanumeric))
            .take(12)
            .filter_map(|(i, g)| target(self.start + i, g.len()))
            .filter(|p| b.contains(p))
            .collect()
    }
}
