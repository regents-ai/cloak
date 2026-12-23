//! Single-action cards with a square illustration, as on regents.sh.

mod catalog;
mod mark;
mod steps;

pub use catalog::INTEGRATION_CARDS;
use mark::Mark;
use std::rc::Rc;
use std::time::Duration;
pub use steps::StepGuide;

use gpui_kit::base::{StyledExt as _, TestSupportExt as _, box_shadow};
use gpui_kit::component::{
    Sizable as _, WindowExt as _,
    button::{Button, ButtonVariants as _},
    dialog::DialogEntrance,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::controls::{CraftLayoutExt as _, a11y_btn, h_row, v_col};
use crate::{BrandMark, LucideIcon, ThemeTokens, a11y_id_from_element_id};

/// A single action in the current Cloak theme. The panel is decorative.
/// Put the whole action on this button so there is a single tab stop.
pub struct ValueCard {
    pub name: SharedString,
    pub headline: SharedString,
    pub line: SharedString,
    pub action: SharedString,
    pub tint: Hsla,
}

impl ValueCard {
    pub fn render(
        self,
        id: impl Into<ElementId>,
        panel: impl IntoElement,
        on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
        cx: &App,
    ) -> impl IntoElement {
        self.render_guide(id, panel, None, on_click, cx)
    }

    fn render_guide(
        self,
        id: impl Into<ElementId>,
        panel: impl IntoElement,
        steps: Option<StepGuide>,
        on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
        cx: &App,
    ) -> impl IntoElement {
        let id = id.into();
        let aid = a11y_id_from_element_id(&id);
        let dark = ThemeTokens::of(cx).dark;
        let ink = Hsla::from(rgb(if dark { 0xf6f5fa } else { 0x171721 }));
        let base = Hsla::from(rgb(if dark { 0x111116 } else { 0xffffff }));
        let label = self.tint.blend(ink.opacity(if dark { 0.36 } else { 0.60 }));
        let arrow = div()
            .when(!cx.reduce_motion(), |el| {
                el.group_hover("value-card", |style| style.left(px(3.)))
            })
            .child(BrandMark::icon(LucideIcon::ArrowRight, 16.));

        let mut description = format!("{} {}", self.headline, self.line);
        if let Some(steps) = steps {
            description.push(' ');
            description.push_str(&steps.description());
        }
        v_col(0.)
            .id(id)
            .group("value-card")
            .role(Role::Button)
            .when_some(aid, |el, id| el.accessibility_id(id))
            .aria_label(format!("{} · {}", self.name, self.action))
            .aria_description(description)
            .tab_index(0)
            .cursor_pointer()
            .card_chrome(
                ThemeTokens::RADIUS_CARD,
                base,
                base.blend(self.tint.opacity(0.26)),
            )
            .overflow_hidden()
            .hover(|s| s.border_color(self.tint.opacity(0.75)))
            .active(|s| s.bg(base.blend(self.tint.opacity(0.10))))
            .focus_visible(|s| {
                s.border_color(ink).shadow(vec![box_shadow(
                    px(0.),
                    px(0.),
                    px(0.),
                    px(3.),
                    rgb(0x7050d1).into(),
                )])
            })
            .on_click(on_click)
            .child(
                div()
                    .w_full()
                    .when(steps.is_none(), |art| art.aspect_square())
                    .flex_shrink_0()
                    .bg(rgb(if dark { 0x07070b } else { 0xf7f8fc }))
                    .child(panel),
            )
            .child(
                v_col(0.)
                    .px(px(18.))
                    .py(px(15.))
                    .text_color(ink)
                    .text_size(px(13.))
                    .line_height(px(18.))
                    .child(div().font_medium().text_color(label).child(self.name))
                    .child(
                        div()
                            .mt(px(9.))
                            .text_size(px(22.))
                            .line_height(px(27.))
                            .child(self.headline),
                    )
                    .child(
                        div()
                            .mt(px(7.))
                            .min_h(px(60.))
                            .text_size(px(14.))
                            .line_height(px(20.))
                            .text_color(ink.opacity(0.72))
                            .child(self.line),
                    )
                    .child(
                        h_row(6.)
                            .mt(px(16.))
                            .pt(px(12.))
                            .border_t_1()
                            .border_color(ink.opacity(0.14))
                            .font_medium()
                            .text_color(ink.opacity(0.85))
                            .group_hover("value-card", |s| s.text_color(ink))
                            .child(self.action)
                            .child(arrow),
                    ),
            )
            .test_support()
    }
}

/// One entry in Cloak’s integration gallery. A click toggles a local example.
/// The stable ID lets a parent choose and place a card without any service dependency.
#[derive(Clone, Copy, IntoElement)]
pub struct IntegrationCard {
    pub id: &'static str,
    pub section: &'static str,
    pub name: &'static str,
    pub headline: &'static str,
    pub line: &'static str,
    pub example: &'static str,
    mark: Mark,
    accent: u32,
}

impl IntegrationCard {
    pub fn find(id: &str) -> Option<Self> {
        INTEGRATION_CARDS
            .iter()
            .chain(catalog::LOCAL_PAGES)
            .find(|entry| entry.id == id)
            .copied()
    }

    /// The trigger is separate from the tile's Open, Pin and website actions.
    fn trigger(self, id: impl Into<ElementId>, name: SharedString) -> Button {
        a11y_btn(id)
            .accessibility_label(format!("More about {name}"))
            .tooltip("More info")
            .on_click(move |_, window, cx| {
                cx.stop_propagation();
                let name = name.clone();
                let example = cx.new(|_| false);
                window.open_dialog(cx, move |dialog, window, cx| {
                    let body =
                        self.face(format!("example-{}", self.id), example.clone(), window, cx);
                    dialog
                        .entrance(DialogEntrance::None)
                        .centered()
                        .width(px(326.))
                        .p(px(12.))
                        .title(name.clone())
                        // Enter already activates the focused card. Keep the dialog open.
                        .on_ok(|_, _, _| false)
                        .child(div().w_full().flex_shrink_0().child(body))
                });
            })
    }

    /// Show a card’s walkthrough outside the dialog with the same name and colors.
    pub fn inline_steps(self) -> Option<impl IntoElement> {
        StepGuide::example(self.id).map(|steps| steps.inline(self.id, self.accent))
    }

    pub fn info_button(self) -> Button {
        self.info_for(format!("info-{}", self.id), self.name)
    }

    pub fn info_for(self, id: impl Into<ElementId>, name: impl Into<SharedString>) -> Button {
        self.trigger(id, name.into())
            .ghost()
            .xsmall()
            .size(px(32.))
            .p_0()
            .child(BrandMark::icon(LucideIcon::Info, 16.))
    }

    /// A single focus target, including the mark, caption and info icon.
    pub fn guide(self, cx: &App) -> Button {
        let art = self
            .mark
            .art(20., ThemeTokens::of(cx).dark, rgb(self.accent), cx);
        self.trigger(format!("guide-{}", self.id), self.name.into())
            .small()
            .outline()
            .max_w_full()
            .h(px(32.))
            .child(art)
            .child(div().text_sm().min_w_0().truncate().child(self.headline))
            .child(BrandMark::icon(LucideIcon::Info, 15.))
    }

    fn face(
        self,
        id: impl Into<ElementId>,
        state: Entity<bool>,
        window: &mut Window,
        cx: &mut App,
    ) -> impl IntoElement {
        let showing = *state.read(cx);
        let dark = ThemeTokens::of(cx).dark;
        let accent = rgb(self.accent);
        let steps = if showing {
            StepGuide::example(self.id)
        } else {
            None
        };
        let panel = if let Some(steps) = steps {
            steps.diagram(accent, true, 0).into_any_element()
        } else if showing {
            self.mark.original(dark, accent, cx)
        } else {
            let mask = window.use_keyed_state((self.id, usize::from(dark)), cx, |_, cx| {
                self.mark.mask(dark, cx)
            });
            Matrix {
                drawing: Drawing::Logo(mask.read(cx).clone(), accent),
                phase: 0.,
            }
            .with_animation(
                "illuminate",
                Animation::new(Duration::from_millis(4400)).with_max_fps(30.),
                |mut panel, phase| {
                    panel.phase = phase;
                    panel
                },
            )
            .into_any_element()
        };
        ValueCard {
            name: self.name.into(),
            headline: if showing { "Example" } else { self.headline }.into(),
            line: if showing { self.example } else { self.line }.into(),
            action: if showing {
                "Back to overview"
            } else {
                "See an example"
            }
            .into(),
            tint: accent.into(),
        }
        .render_guide(
            id,
            panel,
            steps,
            move |_, _, cx| {
                state.update(cx, |example, cx| {
                    *example = !*example;
                    cx.notify();
                });
            },
            cx,
        )
    }
}

impl RenderOnce for IntegrationCard {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let state = window.use_keyed_state(self.id, cx, |_, _| false);
        self.face(self.id, state, window, cx)
    }
}

enum Drawing {
    Local(Page),
    Logo(Rc<[f32]>, Rgba),
}

/// A three-step illustration of local inference. Uses only example copy, no model or network.
#[derive(IntoElement)]
pub struct LocalAiCard {
    id: ElementId,
}

impl LocalAiCard {
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self { id: id.into() }
    }
}

#[derive(Clone, Copy)]
enum Page {
    Intro,
    Prompt,
    Model,
    Reply,
}

impl RenderOnce for LocalAiCard {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        use Page::*;
        let state = window.use_keyed_state(self.id.clone(), cx, |_, _| Intro);
        let page = *state.read(cx);
        let (name, headline, line, action, next) = match page {
            Intro => (
                "Local AI",
                "Chat offline.",
                "Download a model once. Then chat on this device, even without Wi-Fi.",
                "Follow a prompt",
                Prompt,
            ),
            Prompt => (
                "Local AI  ·  1 of 3",
                "You ask Cloak.",
                "“Make a checklist. Jo edits the draft, then Sam sends it to the team.”",
                "See where it runs",
                Model,
            ),
            Model => (
                "Local AI  ·  2 of 3",
                "The model runs here.",
                "Cloak turns your notes into tasks without sending them to the cloud.",
                "Read the reply",
                Reply,
            ),
            Reply => (
                "Local AI  ·  3 of 3",
                "Your checklist.",
                "1. Jo edits the draft.\n2. Sam sends it to the team.",
                "Back to the start",
                Intro,
            ),
        };
        // A brief sweep on each page, then no scheduled frames. GPUI jumps to
        // the settled frame when the app requests reduced motion.
        let panel = Matrix {
            drawing: Drawing::Local(page),
            phase: 0.,
        }
        .with_animation(
            ("local-ai-panel", page as usize),
            Animation::new(Duration::from_millis(4800)).with_max_fps(30.),
            |mut panel, progress| {
                panel.phase = progress;
                panel
            },
        );
        ValueCard {
            name: name.into(),
            headline: headline.into(),
            line: line.into(),
            action: action.into(),
            tint: rgb(0xbba3ff).into(),
        }
        .render(
            self.id,
            panel,
            move |_, _, cx| {
                state.update(cx, |page, cx| {
                    *page = next;
                    cx.notify();
                });
            },
            cx,
        )
    }
}

#[derive(IntoElement)]
struct Matrix {
    drawing: Drawing,
    phase: f32,
}

impl RenderOnce for Matrix {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let view = window.current_view();
        div()
            .size_full()
            .when(!cx.reduce_motion(), |el| {
                el.on_mouse_move(move |_, _, cx| cx.notify(view))
            })
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, _, window, cx| self.paint(bounds, window, cx),
                )
                .size_full(),
            )
    }
}

#[derive(Clone, Copy)]
enum Dot {
    Field,
    Outline,
    Light,
    Brand(f32),
}

impl Page {
    // Logical coordinates are relative to the middle of a 45 × 45 LED matrix.
    fn dot(self, x: i32, y: i32) -> Dot {
        use Dot::*;
        let (u, v) = (x.abs(), y.abs());
        let spark = |x: i32, y: i32| (x.abs() + 2) * (y.abs() + 2) <= 17;
        let (edge, lit) = match self {
            Self::Intro => {
                let screen = u <= 14
                    && (-11..=8).contains(&y)
                    && u - y <= 23
                    && (u >= 13 || y <= -10 || u - y >= 22 || y >= 7);
                let base = (10..=11).contains(&y) && u + y <= 27;
                (screen || base, spark(x, y + 1) || (y == 10 && u <= 3))
            }
            Self::Prompt => {
                let paper = u <= 10 && v <= 13 && x - y <= 16;
                let fold = x >= 3 && y <= -6 && (x <= 4 || y >= -7 || x - y >= 15);
                let lines = matches!(y, -2 | -1 | 3 | 4 | 8 | 9) && (-6..=6).contains(&x);
                (
                    paper && (u >= 9 || v >= 12 || fold),
                    lines && (y < 8 || x <= 1),
                )
            }
            Self::Model => {
                let rim = (9..=10).contains(&u.max(v));
                let pins = (11..=14).contains(&u.max(v)) && u.min(v) <= 6 && u.min(v) % 3 == 0;
                (rim || pins, spark(x, y))
            }
            Self::Reply => {
                let bubble = u <= 13 && (y + 2).abs() <= 10 && u + (y + 2).abs() <= 20;
                let tail =
                    (8..=13).contains(&y) && (-9..=4 - y).contains(&x) && (x <= -8 || x + y >= 3);
                let rim = u >= 12
                    || y <= -11
                    || u + (y + 2).abs() >= 19
                    || (y >= 7 && !(-7..=-5).contains(&x));
                let check = (-6..=6).contains(&x) && (y + (x + 2).abs() - 2).abs() <= 1;
                ((bubble && rim) || tail, check)
            }
        };
        if lit {
            Light
        } else if edge {
            Outline
        } else {
            Field
        }
    }
}

impl Matrix {
    fn paint(&self, bounds: Bounds<Pixels>, window: &mut Window, cx: &App) {
        if !bounds.intersects(&window.content_mask().bounds) {
            return;
        }
        let dark = ThemeTokens::of(cx).dark;
        let (side, accent) = match self.drawing {
            Drawing::Local(_) => (45, rgb(0x8757ff)),
            Drawing::Logo(_, color) => (mark::SIDE, color),
        };
        let pitch = bounds.size.width / side as f32;
        let half = side / 2;
        let ink = rgb(if dark { 0xffffff } else { 0x151525 });
        let tint = accent.blend(ink.alpha(if dark { 0. } else { 0.22 }));
        let center = bounds.center();
        let violet = tint;
        let lilac = if dark { rgb(0xd8cdff) } else { rgb(0x5440b6) };
        let mint = rgb(if dark { 0x81ffda } else { 0x008669 });
        let sweep = 2. * self.phase;
        let mouse = window.mouse_position();
        let cursor = (!cx.reduce_motion() && bounds.contains(&mouse)).then(|| {
            let p = mouse - center;
            (p.x / pitch, p.y / pitch)
        });
        for y in -half..=half {
            for x in -half..=half {
                let (dx, dy) = (x as f32, y as f32);
                let distance = dx.hypot(dy);
                let wave = ((dx + dy * 0.55) / 52. - sweep + 0.45).rem_euclid(1.);
                let spot = cursor.map_or(0., |(x, y)| {
                    (1. - ((dx - x).powi(2) + (dy - y).powi(2)) / 55.)
                        .max(0.)
                        .powi(2)
                });
                let beam = (1. - (wave - 0.5).abs() * 8.).max(spot);
                let echo = (distance * 0.8 - sweep * std::f32::consts::TAU).cos() * 0.5 + 0.5;
                let dot = match &self.drawing {
                    Drawing::Local(page) => page.dot(x, y),
                    Drawing::Logo(samples, _) => {
                        let weight = samples[((y + half) * side + x + half) as usize];
                        if weight > 0.055 {
                            Dot::Brand(weight)
                        } else {
                            Dot::Field
                        }
                    }
                };
                let (radius, color) = match dot {
                    Dot::Brand(weight) => {
                        let strength = weight.sqrt();
                        let highlight =
                            (0.09 + 0.22 * echo + 0.52 * beam) * if dark { 1. } else { 0.65 };
                        (
                            0.15 + strength * 0.27 + 0.04 * beam,
                            tint.blend(ink.alpha(highlight))
                                .opacity(0.30 + strength * 0.70),
                        )
                    }
                    Dot::Field => {
                        let falloff = (1. - distance / 27.).max(0.);
                        let glow = ((0.12 + 0.48 * echo + 0.32 * beam) * falloff).max(spot);
                        (0.10 + 0.24 * glow, violet.opacity(0.12 + glow * 0.70))
                    }
                    Dot::Outline => (
                        0.345 + 0.075 * beam,
                        violet.blend(lilac.alpha(0.15 + 0.42 * echo + 0.4 * beam)),
                    ),
                    Dot::Light => (0.39 + 0.055 * beam, mint.blend(ink.alpha(0.65 * beam))),
                };
                let pos = center + point(pitch * dx, pitch * dy);
                // The drawing lights outward from the center on entry.
                let reveal = (self.phase * 90. - distance * 0.23).clamp(0., 1.);
                let r = pitch * (0.09 + (radius - 0.09) * reveal);
                let dot = Bounds::new(pos - point(r, r), size(r * 2., r * 2.));
                window.paint_quad(fill(dot, color).corner_radii(r));
            }
        }
    }
}
