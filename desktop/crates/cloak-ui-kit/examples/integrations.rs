//! Run from desktop with `cargo run -p cloak-ui-kit --example integrations`.

extern crate gpui_kit as gpui;

use cloak_ui_kit::{
    BrandMark, Btn, CloakAssets, INTEGRATION_CARDS, InputCap, LucideIcon, SearchInput, ThemeTokens,
};
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::{
    Sizable as _, Theme, ThemeMode, h_flex,
    input::{InputEvent, InputState},
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

struct Gallery {
    query: Entity<InputState>,
    section: &'static str,
    first: usize,
}

impl Gallery {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let query = cx.new(|cx| InputCap::capped_input(window, cx, "Search integrations", 100));
        cx.subscribe_in(&query, window, |this, _, event: &InputEvent, _, cx| {
            if matches!(event, InputEvent::Change) {
                this.first = 0;
                cx.notify();
            }
        })
        .detach();
        Self {
            query,
            section: "All",
            first: 0,
        }
    }
}

impl Render for Gallery {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = ThemeTokens::of(cx);
        let width = f32::from(window.viewport_size().width);
        let pad = if width < 680. { 16. } else { 32. };
        let gap = 16.;
        let available = width - 2. * pad;
        let columns = ((available + gap) / (282. + gap)).floor().clamp(1., 5.) as usize;
        let card_width = ((available + gap) / columns as f32 - gap).min(348.).floor();
        let search = self.query.read(cx).value().trim().to_lowercase();
        let matches: Vec<_> = INTEGRATION_CARDS
            .iter()
            .filter(|c| {
                (self.section == "All" || c.section == self.section)
                    && (search.is_empty()
                        || [c.name, c.id, c.headline, c.line]
                            .iter()
                            .any(|s| s.to_lowercase().contains(&search)))
            })
            .collect();
        let start = self.first / columns * columns;
        let end = (start + columns).min(matches.len());
        let header = h_flex()
            .w_full()
            .flex_wrap()
            .gap_3()
            .justify_between()
            .child(
                h_flex()
                    .gap_3()
                    .child(BrandMark::crown(32., theme.fg))
                    .child(
                        div()
                            .text_size(px(23.))
                            .font_semibold()
                            .child("Integrations"),
                    ),
            )
            .child(
                h_flex()
                    .gap_3()
                    .child(div().w(px(198.)).child(SearchInput::field(
                        "search",
                        &self.query,
                        None,
                        cx,
                    )))
                    .child(
                        Btn::ghost(
                            "theme",
                            if theme.dark { "Light" } else { "Dark" },
                            move |_, window, cx| {
                                Theme::change(
                                    if theme.dark {
                                        ThemeMode::Light
                                    } else {
                                        ThemeMode::Dark
                                    },
                                    Some(window),
                                    cx,
                                );
                            },
                        )
                        .small()
                        .child(BrandMark::icon(
                            if theme.dark {
                                LucideIcon::Sun
                            } else {
                                LucideIcon::Moon
                            },
                            15.,
                        )),
                    ),
            );
        let tabs = h_flex().gap_1().flex_wrap().children(
            [
                "All", "Cloud", "Work", "Local", "Private", "Apps", "Regents",
            ]
            .map(|section| {
                Btn::choice(
                    format!("tab-{section}"),
                    section,
                    self.section == section,
                    cx.listener(move |this, _, _, cx| {
                        this.first = 0;
                        this.section = section;
                        cx.notify();
                    }),
                )
                .small()
            }),
        );
        let pages = h_flex()
            .gap_2()
            .child(
                div()
                    .text_size(px(13.))
                    .text_color(theme.muted_fg)
                    .font_features(ThemeTokens::tabular_nums())
                    .child(if matches.is_empty() {
                        "No results".to_owned()
                    } else {
                        format!("{}–{} of {}", start + 1, end, matches.len())
                    }),
            )
            .child(
                Btn::of(
                    "prev",
                    "Previous",
                    Btn::Ghost,
                    start == 0,
                    cx.listener(move |this, _, _, cx| {
                        this.first = start.saturating_sub(columns);
                        cx.notify();
                    }),
                )
                .small(),
            )
            .child(
                Btn::of(
                    "next",
                    "Next",
                    Btn::Ghost,
                    end == matches.len(),
                    cx.listener(move |this, _, _, cx| {
                        this.first = end;
                        cx.notify();
                    }),
                )
                .small(),
            );
        v_flex()
            .id("gallery")
            .size_full()
            .overflow_y_scroll()
            .bg(theme.canvas)
            .text_color(theme.fg)
            .px(px(pad))
            .py(px(24.))
            .gap(px(20.))
            .child(header.flex_shrink_0())
            .child(
                h_flex()
                    .flex_shrink_0()
                    .w_full()
                    .flex_wrap()
                    .justify_between()
                    .gap_2()
                    .child(tabs)
                    .child(pages),
            )
            .child(
                h_flex()
                    .w_full()
                    .flex_shrink_0()
                    .items_start()
                    .gap(px(gap))
                    .when(columns == 1, |row| row.justify_center())
                    .children(
                        matches[start..end]
                            .iter()
                            .map(|card| div().w(px(card_width)).flex_shrink_0().child(**card)),
                    ),
            )
            .when(matches.is_empty(), |col| {
                col.child(
                    div()
                        .text_color(theme.muted_fg)
                        .child("No matches in this section. Try another name or select All."),
                )
            })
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
            window_min_size: Some(size(px(372.), px(540.))),
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                None,
                size(px(1312.), px(680.)),
                cx,
            ))),
            titlebar: Some(TitlebarOptions {
                title: Some("Cloak · Integrations".into()),
                ..Default::default()
            }),
            ..Default::default()
        };
        gpui_kit::open_window(options, cx, |window, cx| {
            cx.new(|cx| Gallery::new(window, cx))
        })
        .detach_and_log_err(cx);
    });
}
