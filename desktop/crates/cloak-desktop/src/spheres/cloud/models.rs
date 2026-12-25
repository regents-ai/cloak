//! Only construct visible rows, even when a provider offers hundreds of models.
use super::{CloudProviderKey, LiveProviderModel, schema::CloudProviderSchema};
use crate::{state::CloakSphere, workspace::WorkspaceWindow};
use cloak_ui_kit::{EmptyState, Format, Row, UiSurface, VirtualList};
use gpui_kit::*;
use std::sync::Arc;

fn live_catalog(
    provider: CloudProviderKey,
    models: Arc<[LiveProviderModel]>,
    cx: &Context<WorkspaceWindow>,
) -> Stateful<Div> {
    let route = provider.id();
    let id = format!("models-{route}");
    let parent = cx.weak_entity();
    let count = models.len();
    let list = uniform_list(format!("{id}-list"), count, move |range, _, cx| {
        range
            .map(|index| {
                let model = &models[index];
                let price = match (&model.input_usd_per_mtok, &model.output_usd_per_mtok) {
                    (Some(i), Some(o)) => format!("${i} / ${o}"),
                    _ => "Price unavailable".into(),
                };
                let mut meta = Vec::new();
                if model.display_name != model.id {
                    meta.push(model.id.clone());
                }
                if let Some(ctx) = model.context_window {
                    meta.push(format!("{} context", Format::thousands(ctx)));
                }
                if let Some(tools) = model.tools {
                    meta.push(Format::pick(tools, "Tools", "No tools").to_owned());
                }
                meta.extend(model.note.clone());
                let parent = parent.clone();
                let model_id = format!("{route}:{}", model.id);
                let name = model.display_name.clone();
                VirtualList::selectable_row(
                    ("cloud-model", index),
                    56.,
                    false,
                    (name.clone().into(), Some(meta.join(" · ").into()), None),
                    UiSurface::quiet(price, cx),
                    move |_, window, cx| {
                        let _ = parent.update(cx, |view, cx| {
                            view.start_provider_chat(route, &model_id, &name, window, cx);
                        });
                    },
                    cx,
                )
            })
            .collect()
    })
    .size_full();
    VirtualList::fixed(id, count.min(5) as f32 * 56., list, cx)
}

impl WorkspaceWindow {
    pub(super) fn render_provider_models_group(
        &self,
        schema: &CloudProviderSchema,
        live_models: Option<&Arc<[LiveProviderModel]>>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        if let Some(models) = live_models {
            return live_catalog(schema.key, models.clone(), cx);
        }
        let id = format!("models-{}", schema.key.id());
        if schema.models.is_empty() {
            let empty = match schema.key {
                CloudProviderKey::Fluence | CloudProviderKey::OffRouter => {
                    "Refresh to see models and prices."
                }
                _ => "Live GET /v1/models discovery loads dynamically once connected.",
            };
            return EmptyState::quiet_group(id, empty, cx);
        }
        let rows = schema.models.iter().map(|m| {
            let price = match m
                .pricing
                .as_ref()
                .and_then(|p| p.input_usd_per_mtok.zip(p.output_usd_per_mtok))
            {
                Some((0.0, 0.0)) => "Free tier".into(),
                Some((i, o)) => format!("${i:.2} / ${o:.2} per 1M tok"),
                None => "Pricing live on connect".into(),
            };
            let style_prefix = if m.model_style == cloak_core::ModelStyleTag::Abliterated {
                "Abliterated · "
            } else {
                ""
            };
            Row::kv_sub(
                m.display_name.clone(),
                format!(
                    "{style_prefix}{} · {} ctx · {}",
                    Format::middle_truncate(&m.upstream_model_id, 46),
                    Format::thousands(m.context_window),
                    Format::pick(m.tools, "Tools", "Text only")
                ),
                price,
                cx,
            )
        });
        UiSurface::group_rows(id, rows, cx)
    }

    pub(super) fn start_provider_chat(
        &mut self,
        route: &str,
        model_id: &str,
        name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.session.read(cx).locked || self.is_any_break_ui_active(cx) {
            return;
        }
        self.saved_work.update(cx, |work, cx| work.sync(window, cx));
        let snap = self.service.workspace_start_new_chat_for_route_with_id(
            route,
            Some(model_id),
            name,
            None,
        );
        let _ = self.navigate_destination(
            Self::default_destination_for_sphere(CloakSphere::Chat),
            window,
            cx,
        );
        self.bind_chat_thread(&snap.active_thread_id, window, cx);
    }
}
