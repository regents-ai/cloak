//! Single-action cards with a square illustration, as on regents.sh.

mod catalog;
mod gpu;
mod mark;
mod motion;
mod steps;

pub use catalog::INTEGRATION_CARDS;
use mark::Mark;
use motion::{Finish, Scene};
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
    pub example_headline: &'static str,
    pub example: &'static str,
    mark: Mark,
    accent: u32,
    motion: (Scene, Finish),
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
                window.open_dialog(cx, move |dialog, _, cx| {
                    let body = self.face(format!("example-{}", self.id), example.clone(), cx);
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

    fn face(self, id: impl Into<ElementId>, state: Entity<bool>, cx: &mut App) -> impl IntoElement {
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
            motion::panel(self.motion, self.accent, move |cx| self.mark.mask(dark, cx))
                .into_any_element()
        };
        ValueCard {
            name: self.name.into(),
            headline: if showing {
                self.example_headline
            } else {
                self.headline
            }
            .into(),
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
        self.face(self.id, state, cx)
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
        let motion = match page {
            Intro => (Scene::Horizon, Finish::Prism),
            Prompt => (Scene::Terminal, Finish::Silk),
            Model => (Scene::Lattice, Finish::Gold),
            Reply => (Scene::Fireballs, Finish::Pulse),
        };
        let panel = motion::panel(motion, 0x8757ff, move |_| {
            image::GrayImage::from_fn(35, 35, |x, y| {
                let lit = page.dot(x as i32 - 17, y as i32 - 17);
                image::Luma([if lit { 255 } else { 0 }])
            })
        });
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

impl Page {
    // Logical coordinates are relative to the middle of the artwork.
    fn dot(self, x: i32, y: i32) -> bool {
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
        edge || lit
    }
}
