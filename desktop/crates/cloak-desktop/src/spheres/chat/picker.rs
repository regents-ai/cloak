//! 2-part Cloud Provider / Model Picker covering all 20+1 routes (Local Built-in, External
//! Loopback, Blackthorn, Venice, NEAR, Pearl, Malibu, Phala, Surplus, Boundless, zkAPI, Orbio,
//! OpenGradient, etc.), First-Turn Route Lock handoff banner, and Missing-Model inline guidance
//! (`PRD §3.2, §4.1, §4.2, §7.3`).

use super::state::{
    ChatViewCtx, begin_chat_model_import, finish_chat_model_import, is_chat_model_importing,
    toggle_xsmall_btn,
};
use cloak_desktop_service::domains::workspace_agent::catalog::{ROUTE_CATALOG, RouteCatalogDef};
use cloak_desktop_service::{ConversationThread, LocalPickerModel};
use cloak_ui_kit::{NoticeTone, end_truncate, format_bytes, format_usd_micros, notice_banner};
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::Input,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

const PICKER_GROUPS: &[&str] = &[
    "Local",
    "Anonymous Cloud",
    "Private Cloud",
    "Orbio",
    "OpenGradient",
];

/// Renders the 2-part Provider Group / Model Picker driven directly by `ROUTE_CATALOG`.
pub(crate) fn render_two_part_route_picker(
    thread: &ConversationThread,
    view_ctx: &ChatViewCtx<'_>,
    cx: &App,
) -> Stateful<Div> {
    let ws = view_ctx.ws;
    let profile = view_ctx.sess.security_profile;
    let offline = view_ctx.sess.offline_session_enforced;
    let ui = view_ctx.ui;
    let service = view_ctx.service;
    let parent = view_ctx.parent;
    let selected_group = ui.read(cx).picker_group.clone();
    let group_routes: Vec<_> = ROUTE_CATALOG
        .iter()
        .filter(|r| r.provider_group == selected_group)
        .collect();

    v_flex()
        .id("chat-two-part-route-picker")
        .w_full()
        .min_w_0()
        .p_3()
        .gap_2()
        .rounded(px(10.))
        .bg(cx.theme().secondary)
        .border_1()
        .border_color(cx.theme().border)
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
                        .child(
                            div()
                                .text_xs()
                                .font_semibold()
                                .child("Model & Route Picker (20+1 routes)"),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(
                                    "Choose where inference runs. Changing routes after turn 1 starts a fresh chat.",
                                ),
                        ),
                )
                .child({
                    let ui_c = ui.clone();
                    Button::new("chat-picker-close")
                        .xsmall()
                        .ghost()
                        .label("Done")
                        .on_click(move |_, _, cx| {
                            ui_c.update(cx, |u, cx| {
                                u.picker_open = false;
                                cx.notify();
                            });
                        })
                }),
        )
        // Part 1: Provider group tabs
        .child(
            h_flex()
                .w_full()
                .gap_1()
                .flex_wrap()
                .children(PICKER_GROUPS.iter().copied().map(|grp| {
                    let active = selected_group == grp;
                    let ui_c = ui.clone();
                    let grp_owned = grp.to_owned();
                    let mut btn = Button::new(format!("chat-picker-grp-{grp}"))
                        .xsmall()
                        .label(grp)
                        .on_click(move |_, _, cx| {
                            ui_c.update(cx, |u, cx| {
                                u.picker_group = grp_owned.clone();
                                cx.notify();
                            });
                        });
                    btn = if active { btn.primary() } else { btn.ghost() };
                    btn
                })),
        )
        // Part 2: Routes & Models inside selected group
        .child(
            v_flex()
                .id("chat-picker-routes-scroll")
                .max_h(px(260.))
                .gap_1p5()
                .overflow_y_scroll()
                .children(group_routes.into_iter().map(|route| {
                    let allowed = route.is_allowed(profile, offline);
                    let tags = route.privacy_tags.join(" · ");
                    let is_builtin_local = route.route_id == "local";
                    let is_blackthorn = route.route_id == "blackthorn";
                    let has_installed_local = ws
                        .local_models
                        .iter()
                        .any(|m| m.running || (m.installed && m.runnable_on_host));
                    v_flex()
                        .w_full()
                        .min_w_0()
                        .p_2()
                        .gap_1()
                        .rounded_sm()
                        .bg(cx.theme().background)
                        .border_1()
                        .border_color(cx.theme().border)
                        .child(
                            h_flex()
                                .w_full()
                                .min_w_0()
                                .items_center()
                                .justify_between()
                                .gap_2()
                                .flex_wrap()
                                .child(
                                    div()
                                        .text_xs()
                                        .font_semibold()
                                        .child(route.display_name),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(cx.theme().muted_foreground)
                                        .min_w_0()
                                        .child(if allowed && is_blackthorn {
                                            let bt_port = service.door_route_settings().blackthorn_port;
                                            format!("{tags} · http://127.0.0.1:{bt_port}/v1")
                                        } else if allowed {
                                            format!("{tags} · {}", route.destination_host)
                                        } else {
                                            format!("Blocked in current profile · {tags}")
                                        }),
                                ),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(route.retention_summary),
                        )
                        .when(is_builtin_local && !has_installed_local, |el| {
                            let par_loc = parent.clone();
                            el.child(
                                h_flex()
                                    .w_full()
                                    .min_w_0()
                                    .items_center()
                                    .justify_between()
                                    .gap_2()
                                    .flex_wrap()
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .text_xs()
                                            .text_color(cx.theme().muted_foreground)
                                            .child(concat!(
                                                "No local model installed yet. Download any ",
                                                "curated model in Local → Models or import a GGUF file."
                                            )),
                                    )
                                    .child(
                                        Button::new("chat-picker-open-local-models")
                                            .xsmall()
                                            .ghost()
                                            .label("Open Local Models")
                                            .on_click(move |_, window, cx| {
                                                par_loc.update(cx, |v, cx| {
                                                    let _ = v.apply_deep_link(
                                                        "cloak://local-models",
                                                        window,
                                                        cx,
                                                    );
                                                });
                                            }),
                                    ),
                            )
                        })
                        .child(if is_builtin_local {
                            render_live_local_model_buttons(
                                thread,
                                &ws.local_models,
                                allowed,
                                service,
                                ui,
                                parent,
                            )
                            .into_any_element()
                        } else if is_blackthorn {
                            render_blackthorn_model_buttons(thread, view_ctx, route, allowed)
                                .into_any_element()
                        } else {
                            catalog_model_buttons(thread, view_ctx, route, allowed).into_any_element()
                        })
                })),
        )
}

fn route_model_button(
    thread: &ConversationThread,
    view_ctx: &ChatViewCtx<'_>,
    route: &RouteCatalogDef,
    allowed: bool,
    mid: String,
    name: String,
    label: String,
) -> Button {
    let rid = route.route_id;
    let selected = thread.selected_route_id == rid
        && (thread.selected_model_id.as_deref() == Some(mid.as_str())
            || (thread.selected_model_id.is_none() && thread.selected_model == name));
    let service = view_ctx.service.clone();
    let parent = view_ctx.parent.clone();
    let ui = view_ctx.ui.clone();
    let is_cloud = route.is_cloud;
    toggle_xsmall_btn(format!("pick-{rid}-{mid}"), label, selected)
        .max_w_full()
        .min_w_0()
        .disabled(!allowed)
        .on_click(move |_, _, cx| {
            let _ =
                service.workspace_request_route_change_with_id(rid, Some(&mid), &name, is_cloud);
            ui.update(cx, |u, cx| {
                u.picker_open = false;
                cx.notify();
            });
            parent.update(cx, |_, cx| cx.notify());
        })
}

fn catalog_model_buttons(
    thread: &ConversationThread,
    view_ctx: &ChatViewCtx<'_>,
    route: &RouteCatalogDef,
    allowed: bool,
) -> Div {
    cloak_ui_kit::row_wrap()
        .w_full()
        .gap_1()
        .children(route.models.iter().map(|m| {
            let cost_note = if m.input_micro_usd_per_1k == 0 {
                "$0".to_owned()
            } else {
                format!("{}/1k in", format_usd_micros(m.input_micro_usd_per_1k))
            };
            route_model_button(
                thread,
                view_ctx,
                route,
                allowed,
                m.id.to_owned(),
                m.display_name.to_owned(),
                format!("{} · {cost_note}", m.display_name),
            )
        }))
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
) -> Div {
    let live_bt = view_ctx.service.blackthorn_live_models();
    if live_bt.is_empty() {
        let parent = view_ctx.parent.clone();
        return catalog_model_buttons(thread, view_ctx, route, allowed).child(
            Button::new("chat-picker-setup-blackthorn")
                .xsmall()
                .ghost()
                .label("Set up Blackthorn")
                .disabled(!allowed)
                .on_click(move |_, window, cx| {
                    parent.update(cx, |v, cx| {
                        let _ = v.apply_deep_link("cloak://cloud/blackthorn", window, cx);
                    });
                }),
        );
    }
    cloak_ui_kit::row_wrap()
        .w_full()
        .gap_1()
        .children(live_bt.into_iter().map(|model_id| {
            let (mid, name) = blackthorn_model_choice(&model_id);
            route_model_button(
                thread,
                view_ctx,
                route,
                allowed,
                mid,
                name,
                format!("{model_id} · Live"),
            )
            .tooltip(model_id)
        }))
}

fn local_model_status_badge(m: &LocalPickerModel) -> &'static str {
    if m.running {
        "Running"
    } else if m.imported && m.installed {
        if m.runnable_on_host {
            "Imported"
        } else {
            "Imported · External runtime"
        }
    } else if m.installed {
        if m.runnable_on_host {
            "Installed"
        } else {
            "Installed · External runtime"
        }
    } else if !m.runnable_on_host {
        "Not installed · External runtime"
    } else {
        "Not installed"
    }
}

fn render_live_local_model_buttons(
    thread: &ConversationThread,
    local_models: &[LocalPickerModel],
    allowed: bool,
    service: &cloak_desktop_service::DesktopService,
    ui: &Entity<super::state::ChatUiState>,
    parent: &Entity<crate::workspace::WorkspaceWindow>,
) -> Stateful<Div> {
    h_flex()
        .id("chat-picker-live-local-models")
        .w_full()
        .gap_1()
        .flex_wrap()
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
            let badge = local_model_status_badge(m);
            let label = format!("{} · {badge}", end_truncate(&m.display_name, 34));
            let svc = service.clone();
            let par = parent.clone();
            let ui_c = ui.clone();
            let mid = m.model_id.clone();
            let mname = m.display_name.clone();
            let mut b = Button::new(format!("pick-local-{}", m.model_id))
                .xsmall()
                .label(label)
                .disabled(!allowed)
                .on_click(move |_, _, cx| {
                    let _ = svc.workspace_request_route_change_with_id(
                        "local",
                        Some(&mid),
                        &mname,
                        false,
                    );
                    ui_c.update(cx, |u, cx| {
                        u.picker_open = false;
                        cx.notify();
                    });
                    par.update(cx, |_, cx| cx.notify());
                });
            b = if is_sel { b.primary() } else { b.ghost() };
            b
        }))
}

/// First-Turn Route Lock banner offering *Start a new chat* with an optional user-reviewed excerpt.
pub(crate) fn render_route_lock_banner(
    thread: &ConversationThread,
    view_ctx: &ChatViewCtx<'_>,
    cx: &App,
) -> Option<Stateful<Div>> {
    let ui = view_ctx.ui;
    let saved_work = view_ctx.saved_work;
    let service = view_ctx.service;
    let parent = view_ctx.parent;
    let prompt = thread.route_change_prompt.as_ref()?;
    let pending = thread.pending_route_switch.clone();
    let pending_model_id = thread.pending_route_switch_model_id.clone();
    let excerpt_inp = ui.read(cx).excerpt_input.clone();

    Some(
        v_flex()
            .id("chat-route-lock-banner")
            .w_full()
            .min_w_0()
            .gap_2()
            .child(notice_banner(
                NoticeTone::SecurityOrange,
                "First-turn route lock protects your history",
                Some(prompt.clone().into()),
                cx,
            ))
            .when_some(pending, |el, (next_route, next_model)| {
                let svc = service.clone();
                let par = parent.clone();
                let ui_c = view_ctx.ui.clone();
                let sw = saved_work.clone();
                let e_inp = excerpt_inp.clone();
                let prev_id = thread.id.clone();
                el.child(
                    h_flex()
                        .w_full()
                        .min_w_0()
                        .gap_2()
                        .items_center()
                        .flex_wrap()
                        .child(
                            Input::new(&excerpt_inp)
                                .id("chat-route-lock-excerpt")
                                .flex_1(),
                        )
                        .child(
                            Button::new("chat-route-lock-new-chat")
                                .xsmall()
                                .primary()
                                .label(format!("Start a new chat on {next_model}"))
                                .on_click(move |_, window, cx| {
                                    sw.update(cx, |e, cx| e.sync(window, cx));
                                    let excerpt = e_inp.read(cx).value().to_string();
                                    let next = svc.workspace_start_new_chat_for_route_with_id(
                                        &next_route,
                                        pending_model_id.as_deref(),
                                        &next_model,
                                        Some(&excerpt),
                                    );
                                    if next.active_thread_id != prev_id {
                                        let next_tid = next.active_thread_id.clone();
                                        ui_c.update(cx, |u, cx| {
                                            u.on_thread_changed(next_tid.clone(), &svc, window, cx);
                                        });
                                        par.update(cx, |w, cx| {
                                            w.bind_chat_thread(&next_tid, window, cx);
                                        });
                                    } else {
                                        par.update(cx, |_, cx| cx.notify());
                                    }
                                }),
                        ),
                )
            }),
    )
}

/// Missing-model inline guidance card (`PRD §4.2`): one tested choice, size, available disk,
/// full clickable wrapped source URL, local file import, and strict offline protection.
pub(crate) fn render_missing_model_card(view_ctx: &ChatViewCtx<'_>, cx: &App) -> Stateful<Div> {
    let ws = view_ctx.ws;
    let offline = view_ctx.sess.offline_session_enforced;
    let ui = view_ctx.ui;
    let service = view_ctx.service;
    let parent = view_ctx.parent;
    let rec = &ws.missing_model_guidance;
    let show_import = ui.read(cx).show_model_import;
    let win_id = parent.read(cx).window_id.clone();
    let model_importing = is_chat_model_importing(
        &win_id,
        view_ctx.sess.locked,
        view_ctx.sess.service_generation,
        cx,
    );
    let import_inp = ui.read(cx).model_import_input.clone();
    let target_thread_id = ws
        .active_thread
        .as_deref()
        .map(|t| t.id.clone())
        .filter(|id| !id.is_empty())
        .or_else(|| (!ws.active_thread_id.is_empty()).then(|| ws.active_thread_id.clone()));
    let url = rec.download_url.clone();

    let details = v_flex()
        .w_full()
        .min_w_0()
        .gap_2()
        .child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(format!(
                    "Recommended curated model: {} [{}] ({}) · Size: {} · Available disk: {}",
                    rec.display_name,
                    rec.model_id,
                    rec.quant_label,
                    format_bytes(rec.size_bytes),
                    format_bytes(rec.available_disk_bytes),
                )),
        )
        .when(!rec.alternative_models.is_empty(), |el| {
            el.child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(format!(
                        "Also curated in Local → Models: {}",
                        rec.alternative_models.join(" · ")
                    )),
            )
        })
        // Full clickable wrapped source URL (PRD §4.2 & §4.3)
        .child({
            let ui_c = ui.clone();
            let url_copy = url.clone();
            v_flex()
                .w_full()
                .min_w_0()
                .p_2()
                .gap_1()
                .rounded_sm()
                .bg(cx.theme().background)
                .border_1()
                .border_color(cx.theme().border)
                .child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(format!("Source URL ({}):", rec.sha256_prefix)),
                )
                .child(
                    div()
                        .w_full()
                        .min_w_0()
                        .text_xs()
                        .text_color(cx.theme().link)
                        .child(url.clone()),
                )
                .child(
                    h_flex().gap_2().flex_wrap().child(
                        Button::new("chat-missing-model-copy-url")
                            .xsmall()
                            .ghost()
                            .label("Copy full URL")
                            .on_click(move |_, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(url_copy.clone()));
                                ui_c.update(cx, |u, cx| {
                                    u.bump_gen_and_toast("Copied verified model URL.");
                                    cx.notify();
                                });
                            }),
                    ),
                )
        });

    v_flex()
        .id("chat-missing-model-card")
        .w_full()
        .min_w_0()
        .p_3()
        .gap_2()
        .rounded(px(10.))
        .bg(cx.theme().secondary)
        .border_1()
        .border_color(cx.theme().border)
        .child(
            div()
                .text_sm()
                .font_semibold()
                .child("No local model ready yet"),
        )
        .child(
            h_flex()
                .w_full()
                .min_w_0()
                .gap_1()
                .flex_wrap()
                .child({
                    let par = parent.clone();
                    Button::new("chat-missing-model-open-local")
                        .xsmall()
                        .primary()
                        .disabled(offline)
                        .accessibility_label(if offline {
                            "Download blocked (Offline)"
                        } else {
                            "Open Local Models to install"
                        })
                        .label(if offline { "Offline" } else { "Local Models" })
                        .tooltip(if offline {
                            "Downloads are off during Offline Session"
                        } else {
                            "Open Local Models to install"
                        })
                        .on_click(move |_, window, cx| {
                            par.update(cx, |v, cx| {
                                let _ = v.apply_deep_link("cloak://local-models", window, cx);
                            });
                        })
                })
                .child({
                    let ui_i = ui.clone();
                    Button::new("chat-missing-model-import-toggle")
                        .xsmall()
                        .ghost()
                        .label(if show_import {
                            "Hide import"
                        } else {
                            "Import local file"
                        })
                        .on_click(move |_, _, cx| {
                            ui_i.update(cx, |u, cx| {
                                u.show_model_import = !u.show_model_import;
                                cx.notify();
                            });
                        })
                }),
        )
        .when(offline, |el| {
            el.child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(rec.offline_blocked_reason),
            )
        })
        .when(show_import, |el| {
            let svc = service.clone();
            let par = parent.clone();
            let ui_c = ui.clone();
            let inp_c = import_inp.clone();
            let par_browse = parent.clone();
            let ui_browse = ui.clone();
            let inp_browse = import_inp.clone();
            let pick_disabled = view_ctx.sess.locked || parent.read(cx).is_any_break_ui_active(cx);
            let win_id_browse = win_id.clone();
            let win_id_submit = win_id.clone();
            let import_disabled = pick_disabled || model_importing;
            el.child(
                h_flex()
                    .w_full()
                    .min_w_0()
                    .gap_2()
                    .items_center()
                    .flex_wrap()
                    .child(
                        Input::new(&import_inp)
                            .id("chat-model-import-input")
                            .flex_1()
                            .min_w(px(140.)),
                    )
                    .child(
                        Button::new("chat-model-import-browse-btn")
                            .xsmall()
                            .ghost()
                            .disabled(import_disabled)
                            .label("Browse…")
                            .accessibility_label("Browse for a .gguf model file or MLX folder")
                            .tooltip(if view_ctx.sess.locked {
                                "Unlock Cloak to browse for a model"
                            } else if model_importing {
                                "Wait for the current model import to finish"
                            } else if pick_disabled {
                                "Disabled while BreakUI preview is active"
                            } else {
                                "Choose a local .gguf file or MLX folder"
                            })
                            .on_click(move |_, window, cx| {
                                let sess = par_browse.read(cx).session.read(cx).clone();
                                if pick_disabled
                                    || sess.locked
                                    || is_chat_model_importing(
                                        &win_id_browse,
                                        sess.locked,
                                        sess.service_generation,
                                        cx,
                                    )
                                {
                                    return;
                                }
                                super::prompt_chat_path_into_input(
                                    PathPromptOptions {
                                        files: true,
                                        directories: true,
                                        multiple: false,
                                        prompt: Some(
                                            "Choose a .gguf model file or MLX folder".into(),
                                        ),
                                    },
                                    inp_browse.clone(),
                                    ui_browse.clone(),
                                    par_browse.clone(),
                                    window,
                                    cx,
                                );
                            }),
                    )
                    .child(
                        Button::new("chat-model-import-submit")
                            .xsmall()
                            .primary()
                            .disabled(import_disabled)
                            .label(if model_importing {
                                "Importing…"
                            } else {
                                "Import offline"
                            })
                            .on_click(move |_, window, cx| {
                                let session = par.read(cx).session.clone();
                                let captured_svc_gen = {
                                    let s = session.read(cx);
                                    if s.locked {
                                        return;
                                    }
                                    s.service_generation
                                };
                                if pick_disabled
                                    || par.read(cx).is_any_break_ui_active(cx)
                                    || is_chat_model_importing(
                                        &win_id_submit,
                                        false,
                                        captured_svc_gen,
                                        cx,
                                    )
                                {
                                    return;
                                }
                                let Some(captured_gen) = begin_chat_model_import(
                                    &win_id_submit,
                                    captured_svc_gen,
                                    window,
                                    cx,
                                ) else {
                                    return;
                                };
                                let weak_par = par.downgrade();
                                let weak_par_obs = weak_par.clone();
                                let weak_ui = ui_c.downgrade();
                                let weak_ui_obs = weak_ui.clone();
                                let wid_obs = win_id_submit.clone();
                                let wid_done = win_id_submit.clone();
                                ui_c.update(cx, |u, cx| {
                                    u.model_import_gen = captured_gen;
                                    u.model_import_session_sub =
                                        Some(cx.observe(&session, move |u, sess, cx| {
                                            let live = sess.read(cx);
                                            if (live.locked
                                                || live.service_generation != captured_svc_gen)
                                                && u.model_import_gen == captured_gen
                                            {
                                                // Reset to sentinel `0` (`begin_chat_model_import`
                                                // only emits `>= 1`) so this deferred cleanup can
                                                // never drop a newer import's session observer.
                                                u.model_import_gen = 0;
                                                let wid_c = wid_obs.clone();
                                                let wu = weak_ui_obs.clone();
                                                let wp = weak_par_obs.clone();
                                                cx.notify();
                                                cx.defer(move |cx| {
                                                    finish_chat_model_import(
                                                        &wid_c,
                                                        captured_gen,
                                                        cx,
                                                    );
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
                                par.update(cx, |_, cx| cx.notify());
                                let p = inp_c.read(cx).value().to_string();
                                let p_bg = p.clone();
                                let svc_bg = svc.clone();
                                let tid_bg = target_thread_id.clone();
                                let win_handle = window.window_handle();
                                let weak_inp = inp_c.downgrade();
                                // Run hashing/persistence on GPUI's non-Tokio background executor
                                // so dropping the last `DesktopService` clone there is safe.
                                cx.spawn(async move |cx| {
                                    let (res, service_valid) = cx
                                        .background_executor()
                                        .spawn(async move {
                                            let res = svc_bg.workspace_import_local_model(
                                                &p_bg,
                                                tid_bg.as_deref(),
                                                Some(captured_svc_gen),
                                            );
                                            let valid = svc_bg.snapshot().is_ok_and(|s| {
                                                !s.locked
                                                    && s.service_generation == captured_svc_gen
                                            });
                                            (res, valid)
                                        })
                                        .await;
                                    let _ = cx.update_window(win_handle, |_, window, cx| {
                                        finish_chat_model_import(&wid_done, captured_gen, cx);
                                        let ui_valid = weak_par
                                            .read_with(cx, |v, cx| {
                                                let s = v.session.read(cx);
                                                !s.locked
                                                    && s.service_generation == captured_svc_gen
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
                                                        u.bump_gen_and_toast(
                                                            "Imported local model offline.",
                                                        );
                                                    } else {
                                                        u.bump_gen_and_toast(concat!(
                                                            "Model path not found or unsupported ",
                                                            "— choose a .gguf file or MLX folder.",
                                                        ));
                                                    }
                                                }
                                                cx.notify();
                                                true
                                            })
                                            .unwrap_or(false);
                                        if gen_matched && session_valid && res.is_ok() {
                                            let _ = weak_inp.update(cx, |s, cx| {
                                                if s.value().as_ref() == p.as_str() {
                                                    s.set_value("", window, cx);
                                                }
                                            });
                                        }
                                        let _ = weak_par.update(cx, |_, cx| cx.notify());
                                    });
                                })
                                .detach();
                            }),
                    ),
            )
        })
        .child(details)
}
