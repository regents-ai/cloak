//! GPU-accelerated motion primitives built directly on `gpui-kit 1.1.0`
//! (`gpui_kit::base::motion::spring`, `gpui_kit::AnimationExt`, and Retina `canvas` painting).
//!
//! - Zero external crates.
//! - Automatically honors `cx.reduce_motion()`.
//! - Zero animation-frame wakeups when paused or settled at `0%` / `100%`.

mod paint;

use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui_kit::base::StyledExt as _;
use gpui_kit::base::motion::{Easing, Spring, spring};
use gpui_kit::component::{ActiveTheme as _, button::Button, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::assets::{BrandMark, LucideIcon};
use crate::controls::{CraftLayoutExt as _, UiSurface, h_between, shrink0};
use crate::tokens::{NoticeTone, ThemeTokens, clamp_unit, safe_px};
use paint::{LuminousRingCanvas, RingPaintSpec};

#[derive(Default)]
struct TintState {
    view: Cell<Option<EntityId>>,
    pulse: Cell<Option<Instant>>,
}

// Button owns hit testing, press, focus and disabled states. Only the tint fades.
#[derive(IntoElement, Default, Clone)]
pub(crate) struct ButtonTint(Rc<TintState>);

impl ButtonTint {
    fn start(&self, cx: &mut App) {
        if !cx.reduce_motion()
            && let Some(view) = self.0.view.get()
        {
            self.0.pulse.set(Some(cx.background_executor().now()));
            cx.notify(view);
        }
    }

    pub(crate) fn attach(
        button: Button,
        click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Button {
        // GPUI owns hover, including its tooltip listener. A second listener panics.
        let release = Self::default();
        button
            .child(release.clone())
            .active(|s| s.opacity(0.88))
            .on_click(move |ev, w, cx| {
                if matches!(ev, ClickEvent::Mouse(_)) {
                    release.start(cx);
                }
                click(ev, w, cx);
            })
    }
}

impl RenderOnce for ButtonTint {
    fn render(self, w: &mut Window, cx: &mut App) -> impl IntoElement {
        let layer = div().absolute().inset_0().rounded(px(5.));
        if cx.reduce_motion() {
            return layer;
        }
        // Carry only the current pulse between frames. No subscription per button.
        let pulse = w.with_global_id("button-tint".into(), |id, w| {
            w.with_element_state(id, |previous: Option<Self>, w| {
                let pulse = previous.and_then(|prev| prev.0.pulse.take());
                self.0.view.set(Some(w.current_view()));
                self.0.pulse.set(pulse);
                (pulse, self)
            })
        });
        let duration = Duration::from_millis(160);
        let Some(start) = pulse else {
            return layer;
        };
        let elapsed = cx
            .background_executor()
            .now()
            .saturating_duration_since(start);
        if elapsed >= duration {
            return layer;
        }
        let ease = Easing::CubicBezier {
            x1: 0.23,
            y1: 1.,
            x2: 0.32,
            y2: 1.,
        };
        w.request_animation_frame();
        let strength = 0.14 * (1. - ease.sample(elapsed.div_duration_f32(duration)));
        layer.bg(w.text_style().color.opacity(strength))
    }
}

/// Default luminous electric-cobalt accent (`#3E6BFF`).
const DEFAULT_COBALT_HEX: u32 = 0x3E6BFF;

/// Layered GPU-rendered circular progress ring with:
/// - Spring-smoothed arc progress (`gpui_kit::base::motion::spring`),
/// - Electric-cobalt gradient sweep + layered bloom + white-hot comet head,
/// - Shimmering radial halftone dot-matrix comet plume behind the leading edge,
/// - Indeterminate orbiting-comet mode when `progress` is `None`, and
/// - Spring-overshoot completion morph from tabular `%` to a glassy cobalt `✓` badge.
#[derive(IntoElement)]
pub struct LuminousProgressRing {
    id: ElementId,
    progress: Option<f32>,
    diameter: f32,
    accent: Option<Hsla>,
    center_label: Option<SharedString>,
    center_sub: Option<SharedString>,
    completed: bool,
    paused: bool,
}

impl LuminousProgressRing {
    /// Creates a determinate (`Some(0.0..=1.0)`) or indeterminate (`None`) luminous ring.
    pub fn new(id: impl Into<ElementId>, progress: Option<f32>) -> Self {
        let clamped = progress.map(clamp_unit);
        let auto_done = clamped.is_some_and(|p| p >= 0.999);
        Self {
            id: id.into(),
            progress: clamped,
            diameter: 164.0,
            accent: None,
            center_label: None,
            center_sub: None,
            completed: auto_done,
            paused: false,
        }
    }

    /// Sets ring diameter in logical pixels (clamped to `48.0..=320.0`).
    pub fn diameter(mut self, diameter_px: f32) -> Self {
        self.diameter = safe_px(diameter_px, 164.0).clamp(48.0, 320.0);
        self
    }

    /// Overrides the ring accent color (defaults to luminous electric cobalt).
    pub fn accent(mut self, color: impl Into<Hsla>) -> Self {
        self.accent = Some(color.into());
        self
    }

    /// Applies a semantic Cloak `NoticeTone` as the ring accent color.
    pub fn tone(mut self, tone: NoticeTone, cx: &App) -> Self {
        self.accent = Some(tone.border_color(cx).into());
        self
    }

    /// Overrides the center primary readout (defaults to tabular `{pct}%`).
    pub fn center_label(mut self, label: impl Into<SharedString>) -> Self {
        self.center_label = Some(label.into());
        self
    }

    /// Sets the muted caption beneath the center readout (e.g. `"Preparing"`, `"Downloading"`).
    pub fn center_sub(mut self, sub: impl Into<SharedString>) -> Self {
        self.center_sub = Some(sub.into());
        self
    }

    /// Explicitly marks the transfer complete, triggering the spring `✓` completion morph.
    pub fn completed(mut self, completed: bool) -> Self {
        self.completed = completed;
        self
    }

    /// Pauses comet shimmer & animation frames while preserving current progress.
    pub fn paused(mut self, paused: bool) -> Self {
        self.paused = paused;
        self
    }
}

impl RenderOnce for LuminousProgressRing {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let dark = cx.theme().is_dark();
        let accent = self
            .accent
            .unwrap_or_else(|| Hsla::from(rgb(DEFAULT_COBALT_HEX)));
        let is_completed = self.completed;
        let is_indeterminate = self.progress.is_none() && !is_completed;
        let target_frac = if is_completed {
            1.0
        } else {
            self.progress.unwrap_or(0.0)
        };

        // 1. Interruptible velocity-preserving spring for arc sweep progress.
        let prog_id = ElementId::from(format!("{}-prog-spring", self.id));
        let smoothed_frac = spring(
            prog_id,
            target_frac,
            Spring::new(Duration::from_millis(320)).with_damping(0.92),
            window,
            cx,
        )
        .clamp(0.0, 1.0);

        // 2. Gentle overshoot spring for the 100% -> glassy checkmark completion morph.
        let done_id = ElementId::from(format!("{}-done-spring", self.id));
        let completion_t = spring(
            done_id,
            if is_completed { 1.0f32 } else { 0.0f32 },
            Spring::new(Duration::from_millis(440)).with_damping(0.70),
            window,
            cx,
        );

        let reduced = cx.reduce_motion();
        let diameter = self.diameter;
        let ring_spec = RingPaintSpec {
            diameter,
            frac: smoothed_frac,
            completion_t,
            indeterminate: is_indeterminate,
            paused: self.paused,
            reduced_motion: reduced,
            dark,
            accent,
            phase: 0.0,
        };

        let should_animate = !reduced
            && !self.paused
            && !is_completed
            && (is_indeterminate || target_frac > 0.002 || smoothed_frac > 0.002);
        let ring_el: AnyElement = if should_animate {
            let anim_id = ElementId::from(format!("{}-comet-anim", self.id));
            LuminousRingCanvas { spec: ring_spec }
                .with_animation(
                    anim_id,
                    Animation::new(Duration::from_millis(2400))
                        .repeat()
                        .with_max_fps(60.0),
                    |mut el, delta| {
                        el.spec.phase = delta;
                        el
                    },
                )
                .into_any_element()
        } else {
            LuminousRingCanvas { spec: ring_spec }.into_any_element()
        };

        // Center tabular readout fades cleanly as the completion badge springs in.
        let text_alpha = (1.0 - completion_t.max(0.0) * 1.45).clamp(0.0, 1.0);
        let pct_int = (smoothed_frac * 100.0).round().clamp(0.0, 100.0) as u32;
        let tok = ThemeTokens::of(cx);
        let font_main = (diameter * 0.22).clamp(13.0, 44.0);
        let font_pct = (font_main * 0.50).clamp(9.0, 22.0);
        let font_sub = (diameter * 0.068).clamp(9.5, 13.0);

        let center_text = (text_alpha > 0.02).then(|| {
            let primary_el: AnyElement = match self.center_label {
                Some(custom) => div()
                    .max_w_full()
                    .truncate()
                    .text_size(px(font_main * 0.72))
                    .font_semibold()
                    .font_features(ThemeTokens::tabular_nums())
                    .text_color(tok.fg.opacity(text_alpha))
                    .child(custom)
                    .into_any_element(),
                None if is_indeterminate => div()
                    .max_w_full()
                    .truncate()
                    .text_size(px(font_main * 0.56))
                    .font_semibold()
                    .text_color(tok.fg.opacity(text_alpha * 0.9))
                    .child("Working")
                    .into_any_element(),
                None => h_flex()
                    .items_baseline()
                    .gap(px(1.5))
                    .child(
                        div()
                            .text_size(px(font_main))
                            .font_medium()
                            .line_height(relative(1.0))
                            .font_features(ThemeTokens::tabular_nums())
                            .text_color(tok.fg.opacity(text_alpha))
                            .child(format!("{pct_int}")),
                    )
                    .child(
                        div()
                            .text_size(px(font_pct))
                            .font_normal()
                            .text_color(tok.muted_fg.opacity(text_alpha * 0.85))
                            .child("%"),
                    )
                    .into_any_element(),
            };
            v_flex()
                .items_center()
                .justify_center()
                .gap(px(3.0))
                .max_w(px(diameter * 0.62))
                .child(primary_el)
                .when_some(self.center_sub, |col, sub| {
                    col.child(
                        div()
                            .max_w_full()
                            .truncate()
                            .text_size(px(font_sub))
                            .font_features(ThemeTokens::tabular_nums())
                            .text_color(tok.muted_fg.opacity(text_alpha * 0.88))
                            .child(sub),
                    )
                })
        });

        div()
            .id(self.id)
            .relative()
            .size(px(diameter))
            .flex_shrink_0()
            .child(ring_el)
            .when_some(center_text, |el, content| {
                el.child(
                    div()
                        .absolute()
                        .inset_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(content),
                )
            })
    }
}

/// Complete satin-glass transfer card composition matching Cloak's design tokens:
/// icon tile + title/subtitle + optional pause/cancel button, centerpiece [`LuminousProgressRing`],
/// and tabular throughput/ETA footer with optional completion CTA pill.
pub struct TransferRingCard {
    id: ElementId,
    title: SharedString,
    subtitle: SharedString,
    icon: LucideIcon,
    progress: Option<f32>,
    diameter: f32,
    center_label: Option<SharedString>,
    center_sub: Option<SharedString>,
    footer_left: Option<SharedString>,
    header_action: Option<AnyElement>,
    footer_action: Option<AnyElement>,
    accent: Option<Hsla>,
    completed: bool,
    paused: bool,
}

impl TransferRingCard {
    pub fn new(
        id: impl Into<ElementId>,
        title: impl Into<SharedString>,
        subtitle: impl Into<SharedString>,
        progress: Option<f32>,
    ) -> Self {
        let clamped = progress.map(clamp_unit);
        let auto_done = clamped.is_some_and(|p| p >= 0.999);
        Self {
            id: id.into(),
            title: title.into(),
            subtitle: subtitle.into(),
            icon: LucideIcon::CloudDownload,
            progress: clamped,
            diameter: 156.0,
            center_label: None,
            center_sub: None,
            footer_left: None,
            header_action: None,
            footer_action: None,
            accent: None,
            completed: auto_done,
            paused: false,
        }
    }

    pub fn icon(mut self, icon: LucideIcon) -> Self {
        self.icon = icon;
        self
    }

    pub fn diameter(mut self, diameter_px: f32) -> Self {
        self.diameter = safe_px(diameter_px, 156.0).clamp(96.0, 240.0);
        self
    }

    pub fn accent(mut self, color: impl Into<Hsla>) -> Self {
        self.accent = Some(color.into());
        self
    }

    pub fn center_label(mut self, label: impl Into<SharedString>) -> Self {
        self.center_label = Some(label.into());
        self
    }

    pub fn center_sub(mut self, sub: impl Into<SharedString>) -> Self {
        self.center_sub = Some(sub.into());
        self
    }

    pub fn footer_left(mut self, text: impl Into<SharedString>) -> Self {
        self.footer_left = Some(text.into());
        self
    }

    pub fn header_action(mut self, el: impl IntoElement) -> Self {
        self.header_action = Some(el.into_any_element());
        self
    }

    pub fn footer_action(mut self, el: impl IntoElement) -> Self {
        self.footer_action = Some(el.into_any_element());
        self
    }

    pub fn completed(mut self, completed: bool) -> Self {
        self.completed = completed;
        self
    }

    pub fn paused(mut self, paused: bool) -> Self {
        self.paused = paused;
        self
    }

    pub fn render(self, cx: &App) -> Stateful<Div> {
        let tok = ThemeTokens::of(cx);
        let accent = self
            .accent
            .unwrap_or_else(|| Hsla::from(rgb(DEFAULT_COBALT_HEX)));
        let bg = if tok.dark {
            Hsla::from(rgb(0x131419))
        } else {
            tok.card_surface
        };
        let border = if self.completed {
            accent.opacity(if tok.dark { 0.34 } else { 0.28 })
        } else {
            tok.border_subtle
        };

        let badge = div()
            .size(px(34.))
            .flex_shrink_0()
            .rounded(px(9.))
            .flex()
            .items_center()
            .justify_center()
            .bg(if tok.dark {
                Hsla::from(rgb(0xFFFFFF)).opacity(0.06)
            } else {
                tok.control_surface
            })
            .border_1()
            .border_color(tok.border_subtle)
            .child(BrandMark::icon(self.icon, 16.).text_color(tok.fg.opacity(0.9)));

        let header = h_between(10.)
            .items_center()
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_2p5()
                    .items_center()
                    .child(badge)
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_0p5()
                            .child(
                                div()
                                    .max_w_full()
                                    .truncate()
                                    .text_sm()
                                    .font_semibold()
                                    .text_color(tok.fg)
                                    .child(self.title),
                            )
                            .child(
                                div()
                                    .max_w_full()
                                    .truncate()
                                    .text_xs()
                                    .font_features(ThemeTokens::tabular_nums())
                                    .text_color(tok.muted_fg)
                                    .child(self.subtitle),
                            ),
                    ),
            )
            .when(!self.completed, |row| {
                row.children(self.header_action.map(shrink0))
            });

        let ring_id = ElementId::from(format!("{}-ring", self.id));
        let mut ring = LuminousProgressRing::new(ring_id, self.progress)
            .diameter(self.diameter)
            .accent(accent)
            .completed(self.completed)
            .paused(self.paused);
        if let Some(lbl) = self.center_label {
            ring = ring.center_label(lbl);
        }
        if let Some(sub) = self.center_sub {
            ring = ring.center_sub(sub);
        }

        let has_footer = self.footer_left.is_some() || self.footer_action.is_some();
        let footer = has_footer.then(|| {
            h_between(10.)
                .items_center()
                .flex_wrap()
                .child(
                    self.footer_left
                        .map(|txt| {
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_xs()
                                .font_features(ThemeTokens::tabular_nums())
                                .text_color(tok.muted_fg)
                                .child(txt)
                                .into_any_element()
                        })
                        .unwrap_or_else(|| div().into_any_element()),
                )
                .children(self.footer_action.map(shrink0))
        });

        v_flex()
            .id(self.id)
            .w_full()
            .p_4()
            .gap_3()
            .card_chrome(18.0, bg, border)
            .child(header)
            .child(h_flex().w_full().justify_center().py_1().child(ring))
            .children(footer)
    }
}

/// Compact inline helper using the same cobalt visual language for tight rows (e.g. pickers).
pub fn luminous_transfer_pill(
    id: impl Into<ElementId>,
    progress: Option<f32>,
    label: impl Into<SharedString>,
    cx: &App,
) -> Div {
    h_flex()
        .gap_2()
        .items_center()
        .child(LuminousProgressRing::new(id, progress).diameter(48.0))
        .child(UiSurface::quiet(label.into(), cx))
}
