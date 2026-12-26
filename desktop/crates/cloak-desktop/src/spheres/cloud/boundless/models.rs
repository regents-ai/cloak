//! Shared model selection for Chat and Cloud.
use super::{BoundlessRailKind, ModelCatalog, WorkspaceWindow};
use cloak_ui_kit::{Btn, UiSurface};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

impl WorkspaceWindow {
    pub(crate) fn boundless_model_rows(
        &self,
        parent: Entity<Self>,
        route: &'static str,
        allowed: bool,
        selected: Option<&str>,
        on_select: impl Fn(&str, &mut Window, &mut App) + Clone + 'static,
        cx: &App,
    ) -> AnyElement {
        let empty = ModelCatalog::default();
        let ui = self.boundless_ui.catalogs.get(route).unwrap_or(&empty);
        let allowed = allowed && self.boundless_scope(cx).is_some();
        let has_unverified = ui
            .models
            .iter()
            .any(|m| m.data_retention.as_deref() != Some("zdr"));
        let label = if ui.loading {
            "Loading…"
        } else if ui.models.is_empty() {
            "Show models"
        } else {
            "Refresh"
        };
        let muted = cx.theme().muted_foreground;
        v_flex()
            .w_full()
            .gap_1()
            .child(
                h_flex()
                    .justify_between()
                    .gap_2()
                    .flex_wrap()
                    .child(UiSurface::quiet("Input / output per 1M tokens", cx))
                    .child(Btn::of(
                        SharedString::from(format!("boundless-models-{route}")),
                        label,
                        Btn::Ghost,
                        !allowed || ui.loading,
                        move |_, _, cx| {
                            parent.update(cx, |w, cx| w.load_boundless_models(route, cx))
                        },
                    )),
            )
            .when_some(ui.error.clone(), |el, msg| {
                el.child(div().text_xs().child(msg))
            })
            .when(has_unverified, |el| {
                el.child(UiSurface::quiet(
                    "Model hosts may keep prompts unless marked ZDR.",
                    cx,
                ))
            })
            .children(ui.models.iter().map(|m| {
                let chosen = selected == Some(m.id.as_str());
                let (id, select) = (m.id.clone(), on_select.clone());
                let privacy = match m.data_retention.as_deref() {
                    Some("zdr") => "ZDR · ",
                    Some("non-zdr") => "Non-ZDR · ",
                    _ => "",
                };
                let price = match &m.pricing {
                    Some(p) => format!("{privacy}${} / ${}", p.input, p.output),
                    None => format!("{privacy}—"),
                };
                let button =
                    Button::new(SharedString::from(format!("boundless-model-{route}-{id}")))
                        .small()
                        .w_full()
                        .disabled(!allowed)
                        .accessibility_label(format!("{id} · {price}"))
                        .child(
                            h_flex()
                                .w_full()
                                .gap_2()
                                .justify_between()
                                .child(div().flex_1().min_w_0().truncate().child(id.clone()))
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .text_xs()
                                        .text_color(muted)
                                        .child(price),
                                ),
                        )
                        .on_click(move |_, wind, cx| select(&id, wind, cx));
                if chosen {
                    button.outline()
                } else {
                    button.ghost()
                }
            }))
            .into_any_element()
    }

    pub(super) fn boundless_model_picker(
        &self,
        method: BoundlessRailKind,
        allowed: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let parent = cx.entity();
        self.boundless_model_rows(
            parent.clone(),
            method.route_id(),
            allowed,
            None,
            move |id, window, cx| {
                parent.update(cx, |w, cx| {
                    w.start_provider_chat(method.route_id(), id, id, window, cx)
                });
            },
            cx,
        )
    }
}
