//! The button keeps the same focus, hover, click and voice-guide target in both states.
use super::*;
use cloak_ui_kit::{BrandMark, VoiceContours};

pub(super) fn control(
    button: Button,
    active: Option<&VoiceContours>,
    level: u8,
    pitch: f32,
    output: bool,
    ring: Option<AnyElement>,
    cx: &App,
) -> AnyElement {
    let button = button.size(px(62.)).rounded(px(31.)).p_0();
    let button = match active {
        Some(_) => button.ghost(),
        None => button
            .primary()
            .child(BrandMark::icon(LucideIcon::Mic, 28.)),
    };
    h_flex()
        .w_full()
        .h(px(80.))
        .justify_center()
        .flex_shrink_0()
        .child(
            h_flex()
                .relative()
                .justify_center()
                .size(px(80.))
                .child(button)
                .children(active.map(|cues| {
                    div()
                        .absolute()
                        .inset_0()
                        .child(cues.duet(level, pitch, output, cx))
                }))
                .children(ring.map(|cue| div().absolute().size(px(62.)).child(cue))),
        )
        .into_any_element()
}
