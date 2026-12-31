//! Local voice animation. Keep only mark numbers, word positions and timing.
mod dust;
mod field;

use crate::ThemeTokens;
use gpui_kit::*;
use image::Frame;
use std::collections::HashMap;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

const HOLD: Duration = Duration::from_millis(1930);
const SPACING: Duration = Duration::from_millis(980);

// One line per tile of duet.png, left to right. Match whole words, taking the
// longest name first so "Oh My Pi" and "Boundless Tempo" each give one cue.
fn mentions(text: &str, mut found: impl FnMut(usize, usize)) {
    static NAMES: OnceLock<HashMap<&str, usize>> = OnceLock::new();
    let names = NAMES.get_or_init(|| {
        include_str!("../assets/duet.txt")
            .lines()
            .enumerate()
            .flat_map(|(tile, line)| line.split('|').map(move |name| (name, tile)))
            .collect()
    });
    let lower = text.to_ascii_lowercase();
    let words: Vec<_> = lower
        .split([',', ';', '.', '、', '，', '،', '؛', '\n', '?', '!', '。'])
        .enumerate()
        .flat_map(|(part, text)| {
            text.split(|c: char| !c.is_alphanumeric())
                .filter(|word| !word.is_empty())
                .map(move |word| (part, word))
        })
        .collect();
    let mut cursor = 0;
    let mut previous = None;
    let mut key = String::new();
    while cursor < words.len() {
        let start = cursor;
        let mut best = None;
        key.clear();
        for (i, &(part, word)) in words[start..].iter().take(7).enumerate() {
            // Keep "Ledger, Trezor" separate, but allow a pause inside "Oh, Lama".
            if best.is_some() && part != words[start].0 {
                break;
            }
            if i > 0 {
                key.push(' ');
            }
            key.push_str(word);
            if let Some(&tile) = names.get(key.as_str()) {
                best = Some((tile, i + 1));
            }
        }
        if let Some((tile, count)) = best {
            let adjacent = |i| {
                words
                    .get(i)
                    .copied()
                    .filter(|&(part, _)| part == words[start].0)
                    .map_or("", |(_, word)| word)
            };
            let before = adjacent(start.wrapping_sub(1));
            let after = adjacent(start + 1);
            // "Circle the mic" is an instruction. "Circle Pay" is a name.
            let ordinary = match words[start].1 {
                "circle" => matches!(after, "the" | "this" | "that" | "my" | "it"),
                "continue" => {
                    before == "please"
                        || matches!(
                            after,
                            "the" | "this" | "with" | "to" | "reading" | "speaking"
                        )
                }
                "voice" => matches!(before, "my" | "your" | "own" | "his" | "her" | "their"),
                _ => false,
            };
            if count > 1 || !ordinary {
                if previous != Some((tile, start)) {
                    found(tile, start);
                }
                previous = Some((tile, start + count));
            }
            cursor += count;
        } else {
            cursor += 1;
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
struct Cue {
    tile: usize,
    at: Instant,
}

#[derive(Default)]
pub struct VoiceContours {
    complete: bool,
    lift: Option<dust::Lift>,
    cues: Vec<Cue>,
    reply: Vec<(usize, usize)>,
}

impl VoiceContours {
    /// Keep the timing of unchanged words. Replace the suffix on a correction,
    /// even if several names arrived together in the same speech update.
    pub fn hear(&mut self, words: &str, complete: bool) {
        if self.complete {
            self.cues.clear();
        }
        self.complete = complete;
        let now = Instant::now();
        let mut n = 0;
        mentions(words, |tile, _| {
            if self.cues.get(n).is_none_or(|c| c.tile != tile) {
                self.cues.truncate(n);
                let at = self.cues.last().map_or(now, |c| now.max(c.at + SPACING));
                self.cues.push(Cue { tile, at });
            }
            n += 1;
        });
        self.cues.truncate(n);
        // Preserve a short spoken list. If the recognizer delivers a large
        // batch at once, catch up to its last name instead of playing a backlog.
        if self
            .cues
            .last()
            .is_some_and(|cue| cue.at > now + SPACING * 4)
        {
            for cue in self.cues.iter_mut().rev().take_while(|cue| cue.at > now) {
                cue.at = now;
            }
        }
    }

    /// Playback has no word timestamps. Start approximate offsets only when the
    /// owning turn starts playing. The caller clears the queue on interruption.
    pub fn prepare_reply(&mut self, spoken: &str) {
        *self = Self::default();
        mentions(spoken, |tile, pos| self.reply.push((tile, pos)));
    }

    pub fn playing(&mut self) -> bool {
        if self.reply.is_empty() {
            return false;
        }
        let now = Instant::now();
        for (tile, pos) in std::mem::take(&mut self.reply) {
            self.cues.push(Cue {
                tile,
                at: now + Duration::from_millis(340 * pos as u64),
            });
        }
        true
    }

    pub fn duet(&self, level: u8, pitch: f32, speaking: bool, cx: &App) -> impl IntoElement {
        let now = Instant::now();
        let still = cx.reduce_motion();
        let (due, upcoming) = self
            .cues
            .split_at(self.cues.partition_point(|c| c.at <= now));
        let cue = due.last().copied().filter(|c| now - c.at < HOLD);
        Duet {
            level: if still { 0. } else { f32::from(level) / 5. },
            pitch: if still { 0. } else { pitch },
            speaking,
            cue,
            next: upcoming.first().map(|c| c.at),
            still,
            dark: ThemeTokens::of(cx).dark,
        }
    }
}

#[derive(Clone, Copy, PartialEq, IntoElement)]
struct Duet {
    level: f32,
    pitch: f32,
    speaking: bool,
    cue: Option<Cue>,
    next: Option<Instant>,
    still: bool,
    dark: bool,
}

struct Surface {
    image: Option<Arc<RenderImage>>,
    field: Option<field::Field>,
    still: Option<Duet>,
    rendering: Option<Task<()>>,
    _visibility: Subscription,
}

impl Surface {
    fn retire(&mut self, cx: &mut App) {
        self.rendering.take();
        if let Some(image) = self.image.take() {
            cx.drop_image(image, None);
        }
    }

    // One paint requests one frame. Only a window painting this control can
    // request another, so an offscreen mic never runs its own animation loop.
    fn present(&mut self, input: Duet, cx: &mut Context<Self>) {
        if self.still == Some(input) {
            return;
        }
        let Some(mut field) = self.field.take() else {
            return;
        };
        self.still = input.still.then_some(input);
        self.rendering = Some(cx.spawn(async move |weak, cx| {
            let now = Instant::now();
            let (field, image) = cx
                .background_executor()
                .spawn(async move {
                    let image = field.draw(input, now);
                    (field, Arc::new(RenderImage::new(vec![Frame::new(image)])))
                })
                .await;
            if !input.still {
                let delay = Duration::from_millis(33).saturating_sub(now.elapsed());
                cx.background_executor().timer(delay).await;
            }
            let published = weak.update(cx, |s, cx| {
                s.field = Some(field);
                if let Some(old) = s.image.replace(image) {
                    cx.drop_image(old, None);
                }
                cx.notify();
            });
            if input.still && published.is_ok() {
                let expiry = input.cue.map(|c| c.at + HOLD);
                if let Some(wake) = expiry.into_iter().chain(input.next).min() {
                    cx.background_executor()
                        .timer(wake.saturating_duration_since(Instant::now()))
                        .await;
                    let _ = weak.update(cx, |_, cx| cx.notify());
                }
            }
        }));
    }
}

impl RenderOnce for Duet {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        canvas(
            move |bounds, window, cx| {
                if !bounds.intersects(&window.content_mask().bounds) {
                    return None;
                }
                let surface = window.use_keyed_state("duet", cx, |window, cx| {
                    let visibility =
                        cx.observe_window_visibility(window, |s: &mut Surface, state, _, cx| {
                            if state.is_visible() {
                                cx.notify();
                            } else {
                                s.retire(cx);
                                s.field = Some(field::Field::default());
                                s.still = None;
                            }
                        });
                    cx.on_release(Surface::retire).detach();
                    Surface {
                        image: None,
                        field: Some(field::Field::default()),
                        still: None,
                        rendering: None,
                        _visibility: visibility,
                    }
                });
                surface.update(cx, |s, cx| s.present(self, cx));
                Some(surface)
            },
            |bounds, surface, window, cx| {
                if let Some(surface) = surface
                    && let Some(image) = &surface.read(cx).image
                {
                    let _ = window.paint_image(
                        bounds,
                        bounds,
                        Corners::default(),
                        image.clone(),
                        0,
                        false,
                    );
                }
            },
        )
        .size_full()
    }
}
