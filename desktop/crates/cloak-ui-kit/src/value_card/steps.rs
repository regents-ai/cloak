//! Four illustrated instructions. The moving dot explains order, never live progress.

use std::time::Duration;

use gpui_kit::base::{StyledExt as _, TestSupportExt as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::controls::v_col;
use crate::tokens::paint_poly;
use crate::{BrandMark, LucideIcon, ThemeTokens};
use LucideIcon as I;

/// A short walkthrough that fits an empty state or the reverse of a value card.
#[derive(Clone, Copy)]
pub struct StepGuide([(LucideIcon, &'static str, &'static str); 4]);

impl StepGuide {
    pub const FILES: Self = Self([
        (I::FolderCheck, "Approve a folder", "In Memory & Projects"),
        (I::Database, "Index files", "Cloak scans on this device"),
        (I::Search, "Search for text", "Try a name or date"),
        (I::BookOpen, "Verify the source", "Check the original lines"),
    ]);

    pub const RECIPES: Self = Self([
        (I::FolderCheck, "Approve a folder", "In Memory & Projects"),
        (
            I::ClipboardList,
            "Pick a recipe",
            "Choose the terms to find",
        ),
        (I::Play, "Run on this device", "Scan the approved files"),
        (I::FileCheck, "Review matches", "Check the cited passages"),
    ]);

    pub const LORA: Self = Self([
        (I::Files, "Model and data", "Use a dataset from Recipes"),
        (
            I::FileCheck,
            "Validate examples",
            "Check the training format",
        ),
        (I::Cpu, "Check memory", "Estimate the model’s fit"),
        (
            I::SlidersHorizontal,
            "Save or train",
            "Training needs a local runner",
        ),
    ]);

    pub(super) fn example(id: &str) -> Option<Self> {
        Some(match id {
            "local_library" => Self::FILES,
            "local-page-recipes" => Self::RECIPES,
            "local_models" => Self([
                (I::Cpu, "Check memory", "Find a model that fits"),
                (I::Download, "Get the model", "Download or import a file"),
                (I::Monitor, "Choose Local", "Select the model in Chat"),
                (I::MessagesSquare, "Chat offline", "Run it on this device"),
            ]),
            "near" => Self([
                (I::FileText, "Write a prompt", "Start with a draft in Cloak"),
                (
                    I::ShieldCheck,
                    "Verify hardware",
                    "Check the server’s identity",
                ),
                (I::Lock, "Encrypt the draft", "Only if the check passes"),
                (I::Send, "Send to NEAR", "The prompt travels encrypted"),
            ]),
            "native-signer-defi" => Self([
                (
                    I::Receipt,
                    "Read the request",
                    "Identify the requesting app",
                ),
                (I::Coins, "Check the asset", "Compare token and amount"),
                (
                    I::UserRound,
                    "Check the recipient",
                    "Compare the full address",
                ),
                (
                    I::ShieldQuestionMark,
                    "Decide",
                    "Decline anything unexpected",
                ),
            ]),
            "imd" => Self([
                (I::Hash, "Find a seat", "Look in the Workers tab"),
                (I::Search, "Inspect the seat", "Check the worker details"),
                (I::Eye, "Add to Watchlist", "Use the seat number"),
                (I::Activity, "Follow activity", "Look for waiting jobs"),
            ]),
            "mobile" => Self([
                (
                    I::QrCode,
                    "Prepare a QR code",
                    "The invitation lasts 5 minutes",
                ),
                (I::ScanLine, "Scan the code", "Use your phone"),
                (
                    I::Smartphone,
                    "Check the name",
                    "Match the requesting device",
                ),
                (I::ShieldCheck, "Allow or deny", "Decide on this computer"),
            ]),
            _ => return None,
        })
    }

    pub(super) fn description(self) -> String {
        self.0
            .map(|(_, title, detail)| format!("{title}. {detail}."))
            .join(" ")
    }

    pub(super) fn diagram(self, tint: Rgba, vertical: bool, play: usize) -> impl IntoElement {
        Diagram {
            steps: self,
            tint,
            vertical,
            phase: 0.,
        }
        .with_animation(
            ("step-path", play),
            Animation::new(Duration::from_millis(2400)).with_max_fps(30.),
            |mut drawing, phase| {
                drawing.phase = phase;
                drawing
            },
        )
    }

    /// In a narrow window the same path runs down the page.
    pub fn inline(self, id: &'static str, tint: u32) -> impl IntoElement {
        InlineGuide {
            steps: self,
            id,
            tint: rgb(tint),
        }
    }
}

#[derive(IntoElement)]
struct InlineGuide {
    steps: StepGuide,
    id: &'static str,
    tint: Rgba,
}

impl RenderOnce for InlineGuide {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let vertical = window.viewport_size().width < px(480.);
        let plays = window.use_keyed_state(self.id, cx, |_, _| 0usize);
        let diagram = self.steps.diagram(self.tint, vertical, *plays.read(cx));
        let reduced = cx.reduce_motion();
        let tone = ThemeTokens::of(cx);
        div()
            .id(self.id)
            .accessibility_id(self.id)
            .relative()
            .w_full()
            .flex_shrink_0()
            .h(px(if vertical { 280. } else { 108. }))
            .rounded(px(10.))
            .border_1()
            .border_color(self.tint.opacity(0.25))
            .bg(self.tint.opacity(if tone.dark { 0.065 } else { 0.045 }))
            .role(if reduced { Role::Image } else { Role::Button })
            .aria_label(if reduced { "Steps" } else { "Replay steps" })
            .aria_description(self.steps.description())
            .when(!reduced, |el| {
                el.tab_index(0)
                    .cursor_pointer()
                    .hover(|s| s.border_color(self.tint.opacity(0.65)))
                    .focus_visible(|s| s.border_color(tone.fg))
                    .on_click(move |_, _, cx| {
                        plays.update(cx, |n, cx| {
                            *n += 1;
                            cx.notify();
                        })
                    })
                    .child(
                        div()
                            .absolute()
                            .top(px(8.))
                            .right(px(9.))
                            .child(BrandMark::icon(I::RotateCcw, 14.).text_color(tone.muted_fg)),
                    )
            })
            .child(diagram)
            .test_support()
    }
}

#[derive(IntoElement)]
struct Diagram {
    steps: StepGuide,
    tint: Rgba,
    vertical: bool,
    phase: f32,
}

impl RenderOnce for Diagram {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = ThemeTokens::of(cx);
        let ink = theme.fg;
        let accent = Hsla::from(self.tint).blend(ink.opacity(if theme.dark { 0.30 } else { 0.40 }));
        let vertical = self.vertical;
        let phase = self.phase * 4.;
        let path = canvas(
            |_, _, _| (),
            move |bounds, _, window, _| {
                paint_path(window, bounds, vertical, phase, accent);
            },
        )
        .absolute()
        .size_full();
        div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .when(!vertical, |d| d.px(px(18.)))
            .when(vertical, |d| d.py(px(14.)).bg(self.tint.opacity(0.045)))
            .child(
                div()
                    .relative()
                    .flex()
                    .size_full()
                    .max_w(px(780.))
                    .when(vertical, |d| d.flex_col())
                    .child(path)
                    .children(self.steps.0.into_iter().enumerate().map(
                        |(ix, (icon, title, detail))| {
                            let pulse = (1. - (phase - ix as f32 - 0.5).abs() * 1.8).max(0.);
                            let tile = div()
                                .flex()
                                .items_center()
                                .justify_center()
                                .flex_shrink_0()
                                .size(px(40.))
                                .rounded(px(11.))
                                .border_1()
                                .border_color(accent.opacity(0.42 + 0.58 * pulse))
                                .bg(theme
                                    .card_surface
                                    .blend(self.tint.opacity(0.11 + 0.32 * pulse).into()))
                                .child(
                                    BrandMark::icon(icon, 21.)
                                        .text_color(accent.blend(ink.opacity(0.45 * pulse))),
                                );
                            let caption = div()
                                .text_size(px(if vertical { 14. } else { 13. }))
                                .line_height(px(17.))
                                .font_medium()
                                .text_color(ink)
                                .child(title);
                            let step = div().flex().flex_1().min_w_0().items_center();
                            if vertical {
                                step.pl(px(19.)).pr(px(8.)).gap_3().child(tile).child(
                                    v_col(3.).min_w_0().child(caption).child(
                                        div()
                                            .text_size(px(12.))
                                            .line_height(px(15.))
                                            .text_color(ink.opacity(0.75))
                                            .child(detail),
                                    ),
                                )
                            } else {
                                step.flex_col()
                                    .pt(px(16.))
                                    .gap_2()
                                    .text_center()
                                    .child(tile)
                                    .child(caption)
                            }
                        },
                    )),
            )
    }
}

// Four equal layout cells. Paint only the links between the stationary icon tiles.
fn paint_path(
    window: &mut Window,
    bounds: Bounds<Pixels>,
    vertical: bool,
    phase: f32,
    accent: Hsla,
) {
    let pitch = f32::from(if vertical {
        bounds.size.height
    } else {
        bounds.size.width
    }) / 4.;
    let pos = |along: f32, across: f32| {
        bounds.origin
            + if vertical {
                point(px(39. + across), px(along))
            } else {
                point(px(along), px(36. + across))
            }
    };
    for i in 0..3 {
        let center = (i as f32 + 0.5) * pitch;
        let start = center + 21.;
        let end = center + pitch - 22.;
        let t = ((phase - i as f32 - 0.5) * 1.4).clamp(0., 1.);
        let head = start + (end - start - 4.) * t;
        let dots = ((end - start - 4.) / 5.).floor() as usize;
        for n in 0..dots {
            let x = start + (n as f32 + 0.5) * (end - start - 4.) / dots as f32;
            let p = pos(x, 0.);
            let r = px(1.);
            let alpha = if x < head { 0.85 } else { 0.40 };
            window.paint_quad(
                fill(
                    Bounds::new(p - point(r, r), size(r * 2., r * 2.)),
                    accent.opacity(alpha),
                )
                .corner_radii(r),
            );
        }
        paint_poly(
            window,
            &[pos(end - 5., -3.), pos(end, 0.), pos(end - 5., 3.)],
            accent,
        );
        if t > 0. && t < 1. {
            for (radius, alpha) in [(7., 0.16), (3.5, 1.)] {
                let r = px(radius);
                window.paint_quad(
                    fill(
                        Bounds::new(pos(head, 0.) - point(r, r), size(r * 2., r * 2.)),
                        accent.opacity(alpha),
                    )
                    .corner_radii(r),
                );
            }
        }
    }
}
