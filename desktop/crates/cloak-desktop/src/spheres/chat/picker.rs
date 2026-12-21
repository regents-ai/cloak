//! 2-part Cloud Provider / Model Picker covering all 20+1 routes (Local Built-in, External
//! Loopback, Blackthorn, Venice, NEAR, Pearl, Malibu, Phala, Surplus, Boundless, zkAPI, Orbio,
//! OpenGradient, etc.), First-Turn Route Lock handoff banner, and Missing-Model inline guidance
//! (`PRD §3.2, §4.1, §4.2, §7.3`).

use super::state::{
    ChatCtx, ChatUiState, ChatViewCtx, begin_chat_model_import, finish_chat_model_import,
    inset_box, is_chat_model_importing, muted_xs,
};
use cloak_core::pearl::{PearlPersistedState, pearl_state_path};
use cloak_core::storage::read_bounded_regular_file_if_present;
use cloak_desktop_service::domains::workspace_agent::catalog::{ROUTE_CATALOG, RouteCatalogDef};
use cloak_desktop_service::{ConversationThread, LocalPickerModel};
use cloak_platform::chrome::{CloakDestination, WorkSubRoute};
use cloak_ui_kit::{
    Btn, NoticeTone, card_box, col, end_truncate, format_bytes, format_usd_micros, notice_banner,
    pick, section_heading_sm, section_heading_xs, wrap_bar,
};
use gpui_kit::component::{ActiveTheme as _, button::Button, h_flex, input::Input, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

const PICKER_GROUPS: &[&str] = &[
    "Local",
    "Anonymous Cloud",
    "Private Cloud",
    "Orbio",
    "OpenGradient",
];

fn route_model_btn(
    ctx: &ChatCtx,
    id: String,
    label: String,
    selected: bool,
    allowed: bool,
    target: (String, String, String, bool),
) -> Button {
    let kind = if selected { Btn::Primary } else { Btn::Ghost };
    ctx.btn(id, label, kind, !allowed, move |ctx, _, cx| {
        ctx.pick_route(&target.0, &target.1, &target.2, target.3, cx);
    })
}

/// Renders the 2-part Provider Group / Model Picker driven directly by `ROUTE_CATALOG`.
pub(crate) fn render_two_part_route_picker(
    thread: &ConversationThread,
    view_ctx: &ChatViewCtx<'_>,
    cx: &App,
) -> Stateful<Div> {
    let ctx = view_ctx.ctx();
    let profile = view_ctx.sess.security_profile;
    let offline = view_ctx.sess.offline_session_enforced;
    let selected_group = view_ctx.ui.read(cx).picker_group.clone();
    let has_installed_local = view_ctx
        .ws
        .local_models
        .iter()
        .any(|m| m.running || (m.installed && m.runnable_on_host));

    card_box("chat-two-part-route-picker", cx)
        .child(
            h_flex()
                .w_full()
                .min_w_0()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .child(section_heading_xs("Models & providers"))
                        .child(muted_xs(
                            "Choose where inference runs. Changing routes after turn 1 starts a fresh chat.",
                            cx,
                        )),
                )
                .child(ctx.act("chat-picker-close", "Done", Btn::Ghost, |ctx, _, cx| {
                    ctx.ui.update(cx, |u, cx| {
                        u.picker_open = false;
                        cx.notify();
                    });
                })),
        )
        .child(wrap_bar().gap_1().children(PICKER_GROUPS.iter().copied().map(|grp| {
            let grp_owned = grp.to_owned();
            let kind = if selected_group == grp {
                Btn::Primary
            } else {
                Btn::Ghost
            };
            ctx.act(format!("chat-picker-grp-{grp}"), grp, kind, move |ctx, _, cx| {
                ctx.ui.update(cx, |u, cx| {
                    u.picker_group = grp_owned.clone();
                    cx.notify();
                });
            })
        })))
        .child(
            v_flex()
                .id("chat-picker-routes-scroll")
                .max_h(px(260.))
                .gap_1p5()
                .overflow_y_scroll()
                .children(
                    ROUTE_CATALOG
                        .iter()
                        .filter(|r| r.provider_group == selected_group)
                        .map(|route| {
                            let allowed = route.is_allowed(profile, offline);
                            let tags = route.privacy_tags.join(" · ");
                            let is_local = route.route_id == "local";
                            let is_blackthorn = route.route_id == "blackthorn";
                            inset_box(cx)
                                .child(
                                    wrap_bar()
                                        .justify_between()
                                        .child(section_heading_xs(route.display_name))
                                        .child(muted_xs(
                                            if allowed && is_blackthorn {
                                                let bt_port =
                                                    view_ctx.service.door_route_settings().blackthorn_port;
                                                format!("{tags} · http://127.0.0.1:{bt_port}/v1")
                                            } else if allowed {
                                                format!("{tags} · {}", route.destination_host)
                                            } else {
                                                format!("Blocked in current profile · {tags}")
                                            },
                                            cx,
                                        )),
                                )
                                .child(muted_xs(route.retention_summary, cx))
                                .when(is_local && !has_installed_local, |el| {
                                    el.child(
                                        wrap_bar()
                                            .justify_between()
                                            .child(
                                                muted_xs(
                                                    "No local model installed yet. Download any \
                                                     curated model in Local → Models or import a \
                                                     GGUF file.",
                                                    cx,
                                                )
                                                .flex_1()
                                                .min_w_0(),
                                            )
                                            .child(ctx.act(
                                                "chat-picker-open-local-models",
                                                "Open Local Models",
                                                Btn::Ghost,
                                                |ctx, w, cx| {
                                                    ctx.parent.update(cx, |v, cx| {
                                                        let _ = v.apply_deep_link(
                                                            "cloak://local-models",
                                                            w,
                                                            cx,
                                                        );
                                                    });
                                                },
                                            )),
                                    )
                                })
                                .child(if is_local {
                                    render_live_local_model_buttons(
                                        thread,
                                        &view_ctx.ws.local_models,
                                        allowed,
                                        &ctx,
                                    )
                                    .into_any_element()
                                } else if is_blackthorn {
                                    render_blackthorn_model_buttons(
                                        thread,
                                        view_ctx,
                                        route,
                                        allowed,
                                        &ctx,
                                    )
                                    .into_any_element()
                                } else if route.route_id == "pearl" {
                                    render_pearl_model_buttons(
                                        thread,
                                        view_ctx,
                                        route,
                                        allowed,
                                        &ctx,
                                        cx,
                                    )
                                    .into_any_element()
                                } else if matches!(
                                    route.route_id,
                                    "boundless_x402" | "boundless_key"
                                ) {
                                    let service = ctx.service.clone();
                                    let view = ctx.parent.clone();
                                    let ui = ctx.ui.clone();
                                    let input = view_ctx.chat_input.clone();
                                    let target_route = route.route_id;
                                    let handoff = matches!(
                                        thread.selected_route_id.as_str(),
                                        "local" | "external_local"
                                    );
                                    let previous = thread.id.clone();
                                    let selected = (thread.selected_route_id == target_route)
                                        .then_some(thread.selected_model_id.as_deref())
                                        .flatten();
                                    ctx.parent.read(cx).boundless_model_rows(
                                        ctx.parent.clone(),
                                        allowed,
                                        selected,
                                        move |id, window, cx| {
                                            if view.read(cx).is_any_break_ui_active(cx)
                                                || view.read(cx).session.read(cx).locked
                                                || input.read(cx).is_composing()
                                            {
                                                return;
                                            }
                                            let draft = input.read(cx).value().to_string();
                                            if handoff {
                                                let sw = view.read(cx).saved_work.clone();
                                                sw.update(cx, |ed, cx| ed.sync(window, cx));
                                                let next = service
                                                    .workspace_start_new_chat_for_route_with_id(
                                                        target_route,
                                                        Some(id),
                                                        id,
                                                        None,
                                                    );
                                                if next.active_thread_id == previous {
                                                    return;
                                                }
                                                let tid = next.active_thread_id.clone();
                                                ui.update(cx, |u, cx| {
                                                    u.on_thread_changed(
                                                        tid.clone(),
                                                        &service,
                                                        window,
                                                        cx,
                                                    );
                                                });
                                                view.update(cx, |w, cx| {
                                                    w.bind_chat_thread(&tid, window, cx);
                                                });
                                                if !draft.is_empty() {
                                                    sw.update(cx, |ed, cx| {
                                                        ed.set_draft(draft, window, cx);
                                                    });
                                                }
                                            } else {
                                                let _ = service
                                                    .workspace_request_route_change_with_id(
                                                        target_route,
                                                        Some(id),
                                                        id,
                                                        true,
                                                    );
                                            }
                                            ui.update(cx, |u, cx| {
                                                u.picker_open = false;
                                                cx.notify();
                                            });
                                            view.update(cx, |_, cx| cx.notify());
                                        },
                                        cx,
                                    )
                                } else {
                                    render_static_model_buttons(thread, route, allowed, &ctx)
                                        .into_any_element()
                                })
                        }),
                ),
        )
}

pub(super) fn blackthorn_model_choice(model_id: &str) -> (String, String) {
    (
        format!("blackthorn:{model_id}"),
        format!("{model_id} (Blackthorn GPU-CC)"),
    )
}

fn render_blackthorn_model_buttons(
    thread: &ConversationThread,
    view_ctx: &ChatViewCtx<'_>,
    route: &RouteCatalogDef,
    allowed: bool,
    ctx: &ChatCtx,
) -> Div {
    let live_bt = view_ctx.service.blackthorn_live_models();
    if live_bt.is_empty() {
        return render_static_model_buttons(thread, route, allowed, ctx).child(ctx.btn(
            "chat-picker-setup-blackthorn",
            "Set up Blackthorn",
            Btn::Ghost,
            !allowed,
            |ctx, w, cx| {
                ctx.parent.update(cx, |v, cx| {
                    let _ = v.apply_deep_link("cloak://cloud/blackthorn", w, cx);
                });
            },
        ));
    }
    wrap_bar().gap_1().children(live_bt.into_iter().map(|model_id| {
        let (mid, name) = blackthorn_model_choice(&model_id);
        let is_sel = thread.selected_route_id == route.route_id
            && (thread.selected_model_id.as_deref() == Some(mid.as_str())
                || (thread.selected_model_id.is_none() && thread.selected_model == name));
        route_model_btn(
            ctx,
            format!("pick-{}-{}", route.route_id, mid),
            format!("{model_id} · Live"),
            is_sel,
            allowed,
            (route.route_id.to_owned(), mid, name, route.is_cloud),
        )
        .tooltip(model_id)
    }))
}

fn render_static_model_buttons(
    thread: &ConversationThread,
    route: &RouteCatalogDef,
    allowed: bool,
    ctx: &ChatCtx,
) -> Div {
    wrap_bar().gap_1().children(route.models.iter().map(|m| {
        let is_sel = thread.selected_route_id == route.route_id
            && (thread.selected_model_id.as_deref() == Some(m.id)
                || (thread.selected_model_id.is_none() && thread.selected_model == m.display_name));
        let cost = if m.input_micro_usd_per_1k == 0 {
            "$0".to_owned()
        } else {
            format!("{}/1k in", format_usd_micros(m.input_micro_usd_per_1k))
        };
        route_model_btn(
            ctx,
            format!("pick-{}-{}", route.route_id, m.id),
            format!("{} · {cost}", m.display_name),
            is_sel,
            allowed,
            (
                route.route_id.to_owned(),
                m.id.to_owned(),
                m.display_name.to_owned(),
                route.is_cloud,
            ),
        )
    }))
}

fn render_pearl_model_buttons(
    thread: &ConversationThread,
    view_ctx: &ChatViewCtx<'_>,
    route: &RouteCatalogDef,
    allowed: bool,
    ctx: &ChatCtx,
    _cx: &App,
) -> Div {
    let models = if !view_ctx.sess.locked
        && let Ok(Some(bytes)) = read_bounded_regular_file_if_present(
            &pearl_state_path(&view_ctx.service.data_dir()),
            4 * 1024 * 1024,
            "pearl_state.json",
        )
        && let Ok(state) = serde_json::from_slice::<PearlPersistedState>(&bytes)
        && let Some(mut catalog) = state.cached_catalog
        && !catalog.models.is_empty()
    {
        let selected = state.profile.selected_model_id.as_deref();
        catalog
            .models
            .sort_by_key(|m| selected != Some(m.id.as_str()));
        wrap_bar()
            .gap_1()
            .children(catalog.models.iter().take(24).map(|m| {
                let stable_id = format!("pearl:{}", m.id);
                let label = m.id.as_str();
                let is_sel = thread.selected_route_id == "pearl"
                    && (thread.selected_model_id.as_deref() == Some(stable_id.as_str())
                        || thread.selected_model_id.as_deref() == Some(m.id.as_str()));
                let btn_label = m
                    .input_usd_per_mtok
                    .filter(|v| v.is_finite() && *v >= 0.0)
                    .map_or_else(|| label.to_owned(), |v| format!("{label} · ${v:.2}/1M"));
                route_model_btn(
                    ctx,
                    format!("pick-pearl-{}", m.id),
                    btn_label,
                    is_sel,
                    allowed,
                    ("pearl".into(), stable_id, label.to_owned(), true),
                )
            }))
    } else {
        render_static_model_buttons(thread, route, allowed, ctx)
    };
    models.child(ctx.nav_btn(
        "chat-picker-refresh-pearl",
        "Refresh Pearl Models",
        CloakDestination::Work {
            sub: WorkSubRoute::Pearl,
            item_id: None,
        },
    ))
}

fn local_model_status_badge(m: &LocalPickerModel) -> &'static str {
    let is_mlx = m.engine.eq_ignore_ascii_case("mlx") || m.engine.eq_ignore_ascii_case("vmlx");
    match (m.running, m.imported, m.installed, m.runnable_on_host) {
        (true, ..) => "Running",
        (false, true, true, true) if is_mlx => "Imported · MLX server",
        (false, true, true, true) => "Imported",
        (false, true, true, false) => "Imported · External runtime",
        (false, false, true, true) if is_mlx => "Installed · MLX server",
        (false, false, true, true) => "Installed",
        (false, false, true, false) => "Installed · External runtime",
        (false, _, false, false) => "Not installed · External runtime",
        (false, _, false, true) => "Not installed",
    }
}

fn render_live_local_model_buttons(
    thread: &ConversationThread,
    local_models: &[LocalPickerModel],
    allowed: bool,
    ctx: &ChatCtx,
) -> Stateful<Div> {
    wrap_bar()
        .id("chat-picker-live-local-models")
        .gap_1()
        .children(local_models.iter().map(|m| {
            let is_sel = thread.selected_route_id == "local"
                && (thread.selected_model_id.as_deref().is_some_and(|sid| {
                    sid.eq_ignore_ascii_case(&m.model_id)
                        || (!m.imported
                            && !m.manifest_name.is_empty()
                            && sid.eq_ignore_ascii_case(&m.manifest_name))
                }) || (thread.selected_model_id.is_none()
                    && !thread.selected_model.trim().is_empty()
                    && thread.selected_model == m.display_name));
            route_model_btn(
                ctx,
                format!("pick-local-{}", m.model_id),
                format!(
                    "{} · {}",
                    end_truncate(&m.display_name, 34),
                    local_model_status_badge(m)
                ),
                is_sel,
                allowed,
                (
                    "local".to_owned(),
                    m.model_id.clone(),
                    m.display_name.clone(),
                    false,
                ),
            )
        }))
}

/// First-Turn Route Lock banner offering *Start a new chat* with an optional user-reviewed excerpt.
pub(crate) fn render_route_lock_banner(
    thread: &ConversationThread,
    view_ctx: &ChatViewCtx<'_>,
    cx: &App,
) -> Option<Stateful<Div>> {
    let prompt = thread.route_change_prompt.as_ref()?;
    let ctx = view_ctx.ctx();
    let excerpt_inp = view_ctx.ui.read(cx).excerpt_input.clone();
    let pending_model_id = thread.pending_route_switch_model_id.clone();

    Some(
        col()
            .id("chat-route-lock-banner")
            .child(notice_banner(
                NoticeTone::SecurityOrange,
                "First-turn route lock protects your history",
                Some(prompt.clone().into()),
                cx,
            ))
            .when_some(
                thread.pending_route_switch.clone(),
                |el, (next_route, next_model)| {
                    let e_inp = excerpt_inp.clone();
                    let prev_id = thread.id.clone();
                    el.child(
                        wrap_bar()
                            .child(
                                Input::new(&excerpt_inp)
                                    .id("chat-route-lock-excerpt")
                                    .flex_1(),
                            )
                            .child(ctx.act(
                                "chat-route-lock-new-chat",
                                format!("Start a new chat on {next_model}"),
                                Btn::Primary,
                                move |ctx, w, cx| {
                                    ctx.saved_work.update(cx, |e, cx| e.sync(w, cx));
                                    let excerpt = e_inp.read(cx).value().to_string();
                                    let next =
                                        ctx.service.workspace_start_new_chat_for_route_with_id(
                                            &next_route,
                                            pending_model_id.as_deref(),
                                            &next_model,
                                            Some(&excerpt),
                                        );
                                    if next.active_thread_id != prev_id {
                                        ctx.switch_thread(next.active_thread_id, w, cx);
                                    } else {
                                        ctx.notify(cx);
                                    }
                                },
                            )),
                    )
                },
            ),
    )
}

fn start_offline_model_import(
    ctx: &ChatCtx,
    win_id: String,
    import_inp: Entity<gpui_kit::component::input::InputState>,
    target_thread_id: Option<String>,
    pick_disabled: bool,
    window: &mut Window,
    cx: &mut App,
) {
    let session = ctx.parent.read(cx).session.clone();
    let captured_svc_gen = {
        let s = session.read(cx);
        if s.locked {
            return;
        }
        s.service_generation
    };
    if pick_disabled
        || ctx.parent.read(cx).is_any_break_ui_active(cx)
        || is_chat_model_importing(&win_id, false, captured_svc_gen, cx)
    {
        return;
    }
    let Some(captured_gen) = begin_chat_model_import(&win_id, captured_svc_gen, window, cx) else {
        return;
    };
    let weak_par = ctx.parent.downgrade();
    let weak_ui = ctx.ui.downgrade();
    let (wid_obs, wp_obs, wu_obs) = (win_id.clone(), weak_par.clone(), weak_ui.clone());
    ctx.ui.update(cx, |u, cx| {
        u.model_import_gen = captured_gen;
        u.model_import_session_sub =
            Some(cx.observe(&session, move |u: &mut ChatUiState, sess, cx| {
                let live = sess.read(cx);
                if (live.locked || live.service_generation != captured_svc_gen)
                    && u.model_import_gen == captured_gen
                {
                    // Reset to sentinel `0` (`begin_chat_model_import` only emits `>= 1`) so this
                    // deferred cleanup can never drop a newer import's session observer.
                    u.model_import_gen = 0;
                    let (wid_c, wu, wp) = (wid_obs.clone(), wu_obs.clone(), wp_obs.clone());
                    cx.notify();
                    cx.defer(move |cx| {
                        finish_chat_model_import(&wid_c, captured_gen, cx);
                        let _ = wu.update(cx, |u, _| {
                            if u.model_import_gen == 0 {
                                u.model_import_session_sub = None;
                            }
                        });
                        let _ = wp.update(cx, |_, cx| cx.notify());
                    });
                }
            }));
        cx.notify();
    });
    ctx.notify(cx);

    let path = import_inp.read(cx).value().to_string();
    let (path_bg, svc_bg) = (path.clone(), ctx.service.clone());
    let (win_handle, weak_inp) = (window.window_handle(), import_inp.downgrade());
    // Run hashing/persistence on GPUI's non-Tokio background executor so dropping the last
    // `DesktopService` clone there is safe.
    cx.spawn(async move |cx| {
        let (res, service_valid) = cx
            .background_executor()
            .spawn(async move {
                let res = svc_bg.workspace_import_local_model(
                    &path_bg,
                    target_thread_id.as_deref(),
                    Some(captured_svc_gen),
                );
                let valid = svc_bg
                    .snapshot()
                    .is_ok_and(|s| !s.locked && s.service_generation == captured_svc_gen);
                (res, valid)
            })
            .await;
        let _ = cx.update_window(win_handle, |_, window, cx| {
            finish_chat_model_import(&win_id, captured_gen, cx);
            let ui_valid = weak_par
                .read_with(cx, |v, cx| {
                    let s = v.session.read(cx);
                    !s.locked && s.service_generation == captured_svc_gen
                })
                .unwrap_or(false);
            let session_valid = service_valid && ui_valid;
            let gen_matched = weak_ui
                .update(cx, |u, cx| {
                    if u.model_import_gen != captured_gen {
                        return false;
                    }
                    u.model_import_session_sub = None;
                    if session_valid {
                        if res.is_ok() {
                            u.show_model_import = false;
                            u.bump_gen_and_toast("Imported local model offline.");
                        } else {
                            u.bump_gen_and_toast(
                                "Model path not found or unsupported — choose a .gguf file or MLX folder.",
                            );
                        }
                    }
                    cx.notify();
                    true
                })
                .unwrap_or(false);
            if gen_matched && session_valid && res.is_ok() {
                let _ = weak_inp.update(cx, |s, cx| {
                    if s.value().as_ref() == path.as_str() {
                        s.set_value("", window, cx);
                    }
                });
            }
            let _ = weak_par.update(cx, |_, cx| cx.notify());
        });
    })
    .detach();
}

/// Missing-model inline guidance card (`PRD §4.2`): one tested choice, size, available disk,
/// full clickable wrapped source URL, local file import, and strict offline protection.
pub(crate) fn render_missing_model_card(view_ctx: &ChatViewCtx<'_>, cx: &App) -> Stateful<Div> {
    let ctx = view_ctx.ctx();
    let offline = view_ctx.sess.offline_session_enforced;
    let rec = &view_ctx.ws.missing_model_guidance;
    let ui_read = view_ctx.ui.read(cx);
    let show_import = ui_read.show_model_import;
    let import_inp = ui_read.model_import_input.clone();
    let win_id = view_ctx.parent.read(cx).window_id.clone();
    let model_importing = is_chat_model_importing(
        &win_id,
        view_ctx.sess.locked,
        view_ctx.sess.service_generation,
        cx,
    );
    let target_thread_id = view_ctx
        .ws
        .active_thread
        .as_deref()
        .map(|t| t.id.clone())
        .filter(|id| !id.is_empty())
        .or_else(|| {
            (!view_ctx.ws.active_thread_id.is_empty()).then(|| view_ctx.ws.active_thread_id.clone())
        });
    let url = rec.download_url.clone();
    let url_copy = url.clone();

    let details = col()
        .child(muted_xs(
            format!(
                "Recommended curated model: {} [{}] ({}) · Size: {} · Available disk: {}",
                rec.display_name,
                rec.model_id,
                rec.quant_label,
                format_bytes(rec.size_bytes),
                format_bytes(rec.available_disk_bytes),
            ),
            cx,
        ))
        .when(!rec.alternative_models.is_empty(), |el| {
            el.child(muted_xs(
                format!(
                    "Also curated in Local → Models: {}",
                    rec.alternative_models.join(" · ")
                ),
                cx,
            ))
        })
        .child(
            inset_box(cx)
                .child(muted_xs(format!("Source URL ({}):", rec.sha256_prefix), cx))
                .child(
                    div()
                        .w_full()
                        .min_w_0()
                        .text_xs()
                        .text_color(cx.theme().link)
                        .child(url),
                )
                .child(wrap_bar().child(ctx.act(
                    "chat-missing-model-copy-url",
                    "Copy full URL",
                    Btn::Ghost,
                    move |ctx, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(url_copy.clone()));
                        ctx.toast("Copied verified model URL.", cx);
                    },
                ))),
        );

    card_box("chat-missing-model-card", cx)
        .child(section_heading_sm("No local model ready yet"))
        .child(
            wrap_bar()
                .gap_1()
                .child(
                    ctx.btn(
                        "chat-missing-model-open-local",
                        pick(offline, "Offline", "Local Models"),
                        Btn::Primary,
                        offline,
                        |ctx, w, cx| {
                            ctx.parent.update(cx, |v, cx| {
                                let _ = v.apply_deep_link("cloak://local-models", w, cx);
                            });
                        },
                    )
                    .accessibility_label(pick(
                        offline,
                        "Download blocked (Offline)",
                        "Open Local Models to install",
                    ))
                    .tooltip(pick(
                        offline,
                        "Downloads are off during Offline Session",
                        "Open Local Models to install",
                    )),
                )
                .child(ctx.act(
                    "chat-missing-model-import-toggle",
                    pick(show_import, "Hide import", "Import local file"),
                    Btn::Ghost,
                    |ctx, _, cx| {
                        ctx.ui.update(cx, |u, cx| {
                            u.show_model_import = !u.show_model_import;
                            cx.notify();
                        });
                    },
                )),
        )
        .when(offline, |el| {
            el.child(muted_xs(rec.offline_blocked_reason, cx))
        })
        .when(show_import, |el| {
            let pick_disabled =
                view_ctx.sess.locked || view_ctx.parent.read(cx).is_any_break_ui_active(cx);
            let import_disabled = pick_disabled || model_importing;
            let (wid_browse, wid_submit) = (win_id.clone(), win_id.clone());
            let (inp_browse, inp_submit) = (import_inp.clone(), import_inp.clone());
            let browse_tip = if view_ctx.sess.locked {
                "Unlock Cloak to browse for a model"
            } else if model_importing {
                "Wait for the current model import to finish"
            } else if pick_disabled {
                "Disabled while BreakUI preview is active"
            } else {
                "Choose a local .gguf file or MLX folder"
            };
            el.child(
                wrap_bar()
                    .child(
                        Input::new(&import_inp)
                            .id("chat-model-import-input")
                            .flex_1()
                            .min_w(px(140.)),
                    )
                    .child(
                        ctx.btn(
                            "chat-model-import-browse-btn",
                            "Browse…",
                            Btn::Ghost,
                            import_disabled,
                            move |ctx, w, cx| {
                                let sess = ctx.parent.read(cx).session.read(cx).clone();
                                if pick_disabled
                                    || sess.locked
                                    || is_chat_model_importing(
                                        &wid_browse,
                                        sess.locked,
                                        sess.service_generation,
                                        cx,
                                    )
                                {
                                    return;
                                }
                                ctx.prompt_path_into_input(
                                    PathPromptOptions {
                                        files: true,
                                        directories: true,
                                        multiple: false,
                                        prompt: Some(
                                            "Choose a .gguf model file or MLX folder".into(),
                                        ),
                                    },
                                    inp_browse.clone(),
                                    w,
                                    cx,
                                );
                            },
                        )
                        .accessibility_label("Browse for a .gguf model file or MLX folder")
                        .tooltip(browse_tip),
                    )
                    .child(ctx.btn(
                        "chat-model-import-submit",
                        pick(model_importing, "Importing…", "Import offline"),
                        Btn::Primary,
                        import_disabled,
                        move |ctx, w, cx| {
                            start_offline_model_import(
                                ctx,
                                wid_submit.clone(),
                                inp_submit.clone(),
                                target_thread_id.clone(),
                                pick_disabled,
                                w,
                                cx,
                            );
                        },
                    )),
            )
        })
        .child(details)
}
