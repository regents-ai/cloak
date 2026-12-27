//! A voice cue belongs to a control in this window. It never takes focus or moves the pointer.
use super::*;
use cloak_desktop_service::domains::voice::speech_words;
use std::time::Instant;

pub(super) struct Cue {
    target: &'static str,
    drawn: Rc<Cell<bool>>,
    pub(super) started: Instant,
}

impl Cue {
    pub(super) fn request(text: &str, correcting: bool) -> Option<Self> {
        let words = speech_words(text, false);
        let words = words
            .trim_start_matches("please ")
            .trim_end_matches(" please");
        let correction = words
            .strip_prefix("actually ")
            .or_else(|| words.strip_prefix("mejor "));
        let words = correction.unwrap_or(words);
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
        .or(correction.filter(|_| correcting))?;
        // The recognizer can settle the request and its correction as one phrase.
        let name = name
            .rsplit_once(" actually ")
            .or_else(|| name.rsplit_once(" mejor "))
            .map_or(name, |(_, revised)| revised)
            .trim_start_matches("the ")
            .trim_start_matches("el ")
            .trim_start_matches("la ");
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
            "language" | "source language" | "idioma" => "translate-from",
            "target language" | "output language" | "idioma de destino" => "translate-to",
            "voice notes" | "notes" | "notas de voz" => "voice-notes",
            "how to stop voice" | "how to stop listening" => "close",
            "send" | "copy" | "example" | "font" | "line spacing" => "",
            _ if name.ends_with(" button") || name.starts_with("botón ") => "",
            _ => return None,
        };
        Some(Self {
            target,
            drawn: Rc::default(),
            started: Instant::now(),
        })
    }

    pub(super) fn feedback(&self, spanish: bool) -> Option<String> {
        if self.drawn.get() {
            return Some(Format::pick(spanish, "Aquí.", "Right here.").into());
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
        if self.target != id {
            return None;
        }
        let drawn = self.drawn.clone();
        let accent = cx.theme().primary;
        let round = id == "mic";
        let ring = canvas(
            |_, _, _| (),
            move |bounds, _, w, _| {
                let outer = bounds.dilate(px(5.));
                drawn.set(!bounds.is_empty() && outer.intersect(&w.content_mask().bounds) == outer);
                if !drawn.get() {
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
