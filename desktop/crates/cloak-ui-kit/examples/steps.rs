//! Replay Cloak's onboarding diagrams with `cargo run -p cloak-ui-kit --example steps`.

extern crate gpui_kit as gpui;

use cloak_ui_kit::{
    BrandMark, Btn, CloakAssets, IntegrationCard, LucideIcon, StepGuide, ThemeTokens,
};
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::{Sizable as _, Theme, ThemeMode, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

struct Preview(usize);

impl Render for Preview {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = ThemeTokens::of(cx);
        let width = f32::from(window.viewport_size().width);
        let column = if width >= 1024. {
            (width - 72.) / 2.
        } else {
            width - 48.
        };
        let gallery = [
            "local_models",
            "near",
            "local_library",
            "local-page-recipes",
            "imd",
            "native-signer-defi",
            "mobile",
            "lora",
        ]
        .map(|id| {
            let (name, panel) = if id == "lora" {
                (
                    "LoRA fine-tuning",
                    StepGuide::LORA
                        .inline("lora-steps", 0x956afc)
                        .into_any_element(),
                )
            } else {
                let card = IntegrationCard::find(id).expect("gallery card");
                (
                    card.name,
                    card.inline_steps()
                        .expect("animated guide")
                        .into_any_element(),
                )
            };
            v_flex()
                .w(px(column))
                .gap_2()
                .child(div().text_size(px(15.)).font_semibold().child(name))
                .child(panel)
        });
        let header = h_flex()
            .w_full()
            .flex_wrap()
            .flex_shrink_0()
            .gap_3()
            .child(BrandMark::crown(30., theme.fg))
            .child(div().text_size(px(23.)).font_semibold().child("Cloak"))
            .child(div().text_color(theme.muted_fg).child("Step guides"))
            .when(!cx.reduce_motion(), |bar| {
                bar.child(
                    Btn::ghost(
                        "replay-all",
                        "Replay all",
                        cx.listener(|this, _, _, cx| {
                            this.0 += 1;
                            cx.notify();
                        }),
                    )
                    .small()
                    .ml_auto()
                    .child(BrandMark::icon(LucideIcon::RotateCcw, 15.)),
                )
            });
        v_flex()
            .size_full()
            .bg(theme.canvas)
            .text_color(theme.fg)
            .p(px(24.))
            .gap(px(20.))
            .child(header)
            .child(
                h_flex()
                    .id(("walkthroughs", self.0))
                    .w_full()
                    .min_h_0()
                    .flex_wrap()
                    .overflow_y_scroll()
                    .gap(px(22.))
                    .children(gallery),
            )
    }
}

fn main() {
    gpui_kit::application().with_assets(CloakAssets).run(|cx| {
        gpui_kit::init(cx);
        for arg in std::env::args().skip(1) {
            match arg.as_str() {
                "--dark" => Theme::change(ThemeMode::Dark, None, cx),
                "--light" => Theme::change(ThemeMode::Light, None, cx),
                "--reduce-motion" => cx.set_reduce_motion(true),
                _ => {}
            }
        }
        cx.on_window_closed(|cx, _| cx.quit()).detach();
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                None,
                size(px(1232.), px(752.)),
                cx,
            ))),
            titlebar: Some(TitlebarOptions {
                title: Some("Cloak · Step guides".into()),
                ..Default::default()
            }),
            ..Default::default()
        };
        gpui_kit::open_window(options, cx, |_, cx| cx.new(|_| Preview(0))).detach_and_log_err(cx);
    });
}
