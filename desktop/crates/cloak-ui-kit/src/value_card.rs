//! Single-action cards with a square illustration, as on regents.sh.

use std::time::Duration;

use gpui_kit::base::{StyledExt as _, TestSupportExt as _, box_shadow};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::controls::{CraftLayoutExt as _, h_row, v_col};
use crate::{BrandMark, LucideIcon, ThemeTokens, a11y_id_from_element_id};

/// A dark, self-contained face in either app theme. The panel is decorative.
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
        let id = id.into();
        let aid = a11y_id_from_element_id(&id);
        let ink = Hsla::from(rgb(0xf6f5fa));
        let base = Hsla::from(rgb(0x111116));
        let arrow = div()
            .when(!cx.reduce_motion(), |el| {
                el.group_hover("value-card", |style| style.left(px(3.)))
            })
            .child(BrandMark::icon(LucideIcon::ArrowRight, 16.));

        v_col(0.)
            .id(id)
            .group("value-card")
            .role(Role::Button)
            .when_some(aid, |el, id| el.accessibility_id(id))
            .aria_label(format!("{} · {}", self.name, self.action))
            .aria_description(format!("{} {}", self.headline, self.line))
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
                    .aspect_square()
                    .flex_shrink_0()
                    .bg(rgb(0x07070b))
                    .child(panel),
            )
            .child(
                v_col(0.)
                    .px(px(18.))
                    .py(px(15.))
                    .text_color(ink)
                    .text_size(px(13.))
                    .line_height(px(18.))
                    .child(div().font_medium().text_color(self.tint).child(self.name))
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
        let panel = Matrix { page, phase: 0. }.with_animation(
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
    page: Page,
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
        let pitch = bounds.size.width / 45.;
        let center = bounds.center();
        let violet = rgb(0x8757ff);
        let lilac = rgb(0xd8cdff);
        let mint = rgb(0x81ffda);
        let sweep = 2. * self.phase;
        let mouse = window.mouse_position();
        let cursor = (!cx.reduce_motion() && bounds.contains(&mouse)).then(|| {
            let p = mouse - center;
            (p.x / pitch, p.y / pitch)
        });
        for y in -22..=22 {
            for x in -22..=22 {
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
                let (radius, color) = match self.page.dot(x, y) {
                    Dot::Field => {
                        let falloff = (1. - distance / 27.).max(0.);
                        let glow = ((0.12 + 0.56 * echo + 0.32 * beam) * falloff).max(spot);
                        (0.10 + 0.24 * glow, violet.opacity(0.12 + glow * 0.70))
                    }
                    Dot::Outline => (
                        0.345 + 0.075 * beam,
                        violet.blend(lilac.alpha(0.15 + 0.42 * echo + 0.4 * beam)),
                    ),
                    Dot::Light => (
                        0.39 + 0.055 * beam,
                        mint.blend(rgb(0xffffff).alpha(0.75 * beam)),
                    ),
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
