//! A voice cue belongs to a control in this window. It never takes focus or moves the pointer.
use super::*;
use cloak_core::voice::speech_words;
use std::time::Instant;

const FROM: &str = "translate-from";
const TO: &str = "translate-to";
const LANGUAGE: &str = "language";

pub(super) struct FollowUp {
    page: CloakDestination,
    at: Instant,
    target: &'static str,
}

impl FollowUp {
    pub(super) fn expired(&self, window: &Window, page: &CloakDestination) -> bool {
        self.at.elapsed() >= Duration::from_secs(10)
            || !window.is_window_active()
            || self.page != *page
    }

    pub(super) fn asking(&self) -> bool {
        self.target == LANGUAGE
    }
}

pub(super) struct Cue {
    target: &'static str,
    drawn: Rc<Cell<Option<&'static str>>>,
    pub(super) started: Instant,
}

fn choice(words: &str, previous: &str) -> Option<&'static str> {
    match words.strip_suffix(" one").unwrap_or(words) {
        "from" | "source" | "first" | "1st" | "origen" | "primero" | "primera" => Some(FROM),
        "to" | "target" | "second" | "2nd" | "destino" | "segundo" | "segunda" => Some(TO),
        "one" | "1" | "uno" if previous == LANGUAGE => Some(FROM),
        "too" | "two" | "2" | "dos" if previous == LANGUAGE => Some(TO),
        "other" | "otra" | "otro" => match previous {
            FROM => Some(TO),
            TO => Some(FROM),
            _ => None,
        },
        _ => None,
    }
}

fn clean_name(words: &str) -> &str {
    words
        .trim_start_matches("the ")
        .trim_start_matches("el ")
        .trim_start_matches("la ")
}

impl Cue {
    pub(super) fn request(text: &str, follow: Option<&FollowUp>) -> Option<Self> {
        let words = speech_words(text, false);
        let words = words
            .trim_start_matches("please ")
            .trim_end_matches(" please");
        let previous = follow.map(|f| f.target);
        let correction = words
            .strip_prefix("actually ")
            .or_else(|| words.strip_prefix("mejor "));
        let words = correction.unwrap_or(words);
        if let Some(last @ (FROM | TO | LANGUAGE)) = previous
            && let Some(target) =
                choice(clean_name(words.strip_prefix("no ").unwrap_or(words)), last)
        {
            return Some(Self::point(target));
        }
        let name = [
            "show me ",
            "highlight ",
            "circle ",
            "point to ",
            "where is ",
            "where do i change ",
            "where can i change ",
            "how do i change ",
            "where's ",
            "muéstrame ",
            "muestrame ",
            "dónde está ",
            "donde esta ",
            "señala ",
        ]
        .iter()
        .find_map(|prefix| words.strip_prefix(prefix))
        .or(correction.filter(|_| follow.is_some()))?;
        // The recognizer can settle the request and its correction as one phrase.
        let name = name
            .rsplit_once(" actually ")
            .or_else(|| name.rsplit_once(" mejor "))
            .map_or(name, |(_, revised)| revised);
        let name = clean_name(name);
        let target = match name
            .trim_end_matches(" button")
            .trim_start_matches("botón de ")
        {
            "mic" | "microphone" | "micrófono" | "microfono" | "crown" => "mic",
            "input" | "text box" | "transcript" | "message box" | "transcripción" => "input",
            "close" | "stop" | "stop voice" | "cerrar" | "detener" => "close",
            "chat" | "quill" => "sphere-chat",
            "local" | "local ai" => "sphere-local",
            "cloud" | "nube" => "sphere-cloud",
            "apps" | "connected apps" | "aplicaciones" => "sphere-apps",
            "money" | "dinero" => "sphere-private-funds",
            "work" | "trabajo" => "sphere-work",
            "regents" => "sphere-regents",
            "settings" | "ajustes" | "configuración" => "sphere-settings",
            "help" | "ayuda" => "sidebar-open-help",
            "translate" | "translation" | "traducir" => "translate-run",
            "language" | "idioma" => LANGUAGE,
            "source language" | "input language" | "idioma de origen" | "from" => FROM,
            "target language" | "output language" | "idioma de destino" | "to" => TO,
            "voice notes" | "notes" | "notas de voz" => "voice-notes",
            "how to stop voice" | "how to stop listening" => "close",
            "send" | "copy" | "example" | "font" | "line spacing" => "",
            _ if name.ends_with(" button") || name.starts_with("botón ") => "",
            _ => return None,
        };
        Some(Self::point(target))
    }

    fn point(target: &'static str) -> Self {
        Self {
            target,
            drawn: Rc::default(),
            started: Instant::now(),
        }
    }

    pub(super) fn follow_up(&self, page: CloakDestination) -> FollowUp {
        FollowUp {
            at: Instant::now(),
            page,
            target: self.drawn.get().unwrap_or(""),
        }
    }

    // Only the selector actually painted inside the viewport can be highlighted.
    pub(super) fn single_selector(&self) -> Option<Self> {
        match (self.target, self.drawn.get()) {
            (LANGUAGE, Some(id @ (FROM | TO))) => Some(Self::point(id)),
            _ => None,
        }
    }

    pub(super) fn feedback(&self, spanish: bool) -> Option<String> {
        if let Some(target) = self.drawn.get() {
            return Some(
                if target == LANGUAGE {
                    Format::pick(spanish, "¿Origen o destino?", "From or To?")
                } else {
                    Format::pick(spanish, "Aquí.", "Right here.")
                }
                .into(),
            );
        }
        (self.started.elapsed() >= Duration::from_millis(400)).then(|| {
            Format::pick(
                spanish,
                "No veo ese control aquí.",
                "I can’t see that control. Which one in Cloak?",
            )
            .into()
        })
    }

    pub(super) fn ring(&self, id: &str, cx: &App) -> Option<AnyElement> {
        if self.target == LANGUAGE {
            let selector = match id {
                FROM => FROM,
                TO => TO,
                _ => return None,
            };
            let seen = self.drawn.clone();
            // Inspect both controls in the same paint pass, without showing two rings.
            return Some(
                canvas(
                    |_, _, _| (),
                    move |bounds, _, w, _| {
                        if visible(bounds, w) {
                            seen.set(Some(match seen.get() {
                                Some(other) if other != selector => LANGUAGE,
                                _ => selector,
                            }));
                        }
                    },
                )
                .absolute()
                .inset_0()
                .into_any_element(),
            );
        }
        let target = self.target;
        if target != id {
            return None;
        }
        let drawn = self.drawn.clone();
        let accent = cx.theme().primary;
        let round = id == "mic";
        let ring = canvas(
            |_, _, _| (),
            move |bounds, _, w, _| {
                drawn.set(visible(bounds, w).then_some(target));
                if drawn.get().is_none() {
                    return;
                }
                let radius = if round { px(40.) } else { px(9.) };
                for (outset, width, alpha) in [(5., 6., 0.17), (4., 2., 1.)] {
                    w.paint_quad(
                        fill(bounds.dilate(px(outset)), hsla(0., 0., 0., 0.))
                            .corner_radii(Corners::all(radius))
                            .border_widths(Edges::all(px(width)))
                            .border_color(accent.alpha(alpha)),
                    );
                }
            },
        )
        .size_full();
        let overlay = div()
            .id(format!("voice-guide-{id}"))
            .absolute()
            .inset_0()
            .child(ring)
            .test_support();
        Some(if cx.reduce_motion() {
            overlay.into_any_element()
        } else {
            overlay
                .with_animation(
                    "voice-guide-pulse",
                    Animation::new(Duration::from_millis(1400))
                        .repeat()
                        .with_max_fps(24.),
                    |el, t| el.opacity(0.8 + 0.2 * (std::f32::consts::TAU * t).cos()),
                )
                .into_any_element()
        })
    }
}

fn visible(bounds: Bounds<Pixels>, w: &Window) -> bool {
    let outer = bounds.dilate(px(5.));
    !bounds.is_empty() && outer.intersect(&w.content_mask().bounds) == outer
}

impl WorkspaceWindow {
    pub(crate) fn voice_ring(&self, id: &str, cx: &App) -> Option<AnyElement> {
        self.shell_overlay_state(cx)?
            .call
            .as_ref()?
            .guide
            .as_ref()?
            .ring(id, cx)
    }
}
