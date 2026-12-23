//! Run from desktop with `cargo run -p cloak-ui-kit --example value_card`.

extern crate gpui_kit as gpui;

use cloak_ui_kit::{CloakAssets, LocalAiCard, ThemeTokens};
use gpui_kit::component::{Theme, ThemeMode};
use gpui_kit::*;

struct Preview;

impl Render for Preview {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(ThemeTokens::of(cx).canvas)
            .p(px(16.))
            .child(
                div()
                    .w_full()
                    .max_w((window.viewport_size().height - px(240.)).clamp(px(240.), px(336.)))
                    .child(LocalAiCard::new("local-ai")),
            )
    }
}

fn main() {
    gpui_kit::application().with_assets(CloakAssets).run(|cx| {
        gpui_kit::init(cx);
        if std::env::args().any(|arg| arg == "--dark") {
            Theme::change(ThemeMode::Dark, None, cx);
        }
        if std::env::args().any(|arg| arg == "--reduce-motion") {
            cx.set_reduce_motion(true);
        }
        cx.on_window_closed(|cx, _| cx.quit()).detach();
        let options = WindowOptions {
            window_min_size: Some(size(px(272.), px(500.))),
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                None,
                size(px(408.), px(600.)),
                cx,
            ))),
            titlebar: Some(TitlebarOptions {
                title: Some("Cloak · Local AI".into()),
                ..Default::default()
            }),
            ..Default::default()
        };
        gpui_kit::open_window(options, cx, |_, cx| cx.new(|_| Preview)).detach_and_log_err(cx);
    });
}
