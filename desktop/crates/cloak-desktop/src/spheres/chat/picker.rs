//! 2-part Cloud Provider / Model Picker covering all 20+1 routes, quick brand strip,
//! First-Turn Route Lock handoff banner, and Missing-Model inline guidance (`PRD §3.2, §4.1, §4.2, §7.3`).

use super::chat_route_brand_mark;
use super::state::{
    ChatCtx, ChatUiState, ChatViewCtx, banner, begin_chat_model_import, finish_chat_model_import,
    inset_box, is_chat_model_importing, marked_btn,
};
use cloak_core::pearl::{PearlPersistedState, pearl_state_path};
use cloak_core::storage::read_bounded_regular_file_if_present;
use cloak_desktop_service::domains::workspace_agent::catalog::{ROUTE_CATALOG, RouteCatalogDef};
use cloak_desktop_service::{ConversationThread, LocalPickerModel};
use cloak_platform::chrome::{CloakDestination, WorkSubRoute};
use cloak_ui_kit::{Btn, CopySecretButton, Format, NoticeTone, SectionTabs, UiSurface};
use gpui_kit::component::{ActiveTheme as _, input::Input, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

const GROUPS: &[(&str, &str)] = &[
    ("Local", "Local"),
    ("Anonymous Cloud", "Anonymous Cloud"),
    ("Private Cloud", "Private Cloud"),
    ("Orbio", "Orbio"),
    ("OpenGradient", "OpenGradient"),
];

pub(super) fn blackthorn_model_choice(model_id: &str) -> (String, String) {
    (
        format!("blackthorn:{model_id}"),
        format!("{model_id} (Blackthorn GPU-CC)"),
    )
}

struct Opt {
    id: String,
    lbl: String,
    sel: bool,
    route: &'static str,
    mid: String,
    name: String,
    cloud: bool,
    tip: Option<String>,
}

fn opt_bar(opts: Vec<Opt>, allowed: bool, ctx: &ChatCtx) -> Div {
    UiSurface::bar().gap_1().children(opts.into_iter().map(|o| {
        let k = if o.sel { Btn::Primary } else { Btn::Ghost };
        let (r, m, n, c) = (o.route, o.mid, o.name, o.cloud);
        let b = ctx.btn(o.id, o.lbl, k, !allowed, move |ctx, _, cx| {
            ctx.pick_route(r, &m, &n, c, cx)
        });
        match o.tip {
            Some(tip) => b.tooltip(tip),
            None => b,
        }
    }))
}

fn static_opts(t: &ConversationThread, r: &RouteCatalogDef) -> Vec<Opt> {
    r.models
        .iter()
        .map(|m| {
            let sel = t.selected_route_id == r.route_id
                && (t.selected_model_id.as_deref() == Some(m.id)
                    || (t.selected_model_id.is_none() && t.selected_model == m.display_name));
            let cost = if m.input_micro_usd_per_1k == 0 {
                "$0".into()
            } else {
                format!("{}/1k in", Format::usd_micros(m.input_micro_usd_per_1k))
            };
            Opt {
                id: format!("pick-{}-{}", r.route_id, m.id),
                lbl: format!("{} · {cost}", m.display_name),
                sel,
                route: r.route_id,
                mid: m.id.into(),
                name: m.display_name.into(),
                cloud: r.is_cloud,
                tip: None,
            }
        })
        .collect()
}

fn local_badge(m: &LocalPickerModel) -> &'static str {
    let mlx = m.engine.eq_ignore_ascii_case("mlx") || m.engine.eq_ignore_ascii_case("vmlx");
    match (m.running, m.imported, m.installed, m.runnable_on_host) {
        (true, ..) => "Running",
        (false, true, true, true) if mlx => "Imported · MLX server",
        (false, true, true, true) => "Imported",
        (false, true, true, false) => "Imported · External runtime",
        (false, false, true, true) if mlx => "Installed · MLX server",
        (false, false, true, true) => "Installed",
        (false, false, true, false) => "Installed · External runtime",
        (false, _, false, false) => "Not installed · External runtime",
        (false, _, false, true) => "Not installed",
    }
}

fn local_options(
    t: &ConversationThread,
    models: &[LocalPickerModel],
    ok: bool,
    ctx: &ChatCtx,
    cx: &App,
) -> AnyElement {
    let expanded = ctx.ui.read(cx).s.show_model_catalog;
    let mut choices = Vec::new();
    let mut hidden = 0;
    for m in models {
        let sel = t.selected_route_id == "local"
            && (t.selected_model_id.as_deref().is_some_and(|s| {
                s.eq_ignore_ascii_case(&m.model_id)
                    || (!m.imported
                        && !m.manifest_name.is_empty()
                        && s.eq_ignore_ascii_case(&m.manifest_name))
            }) || (t.selected_model_id.is_none()
                && !t.selected_model.trim().is_empty()
                && t.selected_model == m.display_name));
        if !sel && !m.installed && !m.running {
            hidden += 1;
            if !expanded {
                continue;
            }
        }
        choices.push(Opt {
            id: format!("pick-local-{}", m.model_id),
            lbl: format!(
                "{} · {}",
                Format::end_truncate(&m.display_name, 34),
                local_badge(m)
            ),
            sel,
            route: "local",
            mid: m.model_id.clone(),
            name: m.display_name.clone(),
            cloud: false,
            tip: Some(m.display_name.clone()),
        });
    }
    opt_bar(choices, ok, ctx)
        .id("chat-picker-live-local-models")
        .when(hidden > 0, |bar| {
            let label = if expanded {
                "Show fewer".to_owned()
            } else {
                format!("Browse models ({hidden})")
            };
            bar.child(
                ctx.act("chat-picker-catalog", label, Btn::Ghost, move |c, _, cx| {
                    c.ui_set(cx, |ui| ui.s.show_model_catalog = !expanded);
                }),
            )
        })
        .into_any_element()
}

fn pearl_opts(t: &ConversationThread, vc: &ChatViewCtx<'_>) -> Option<Vec<Opt>> {
    if vc.sess.locked {
        return None;
    }
    let bytes = read_bounded_regular_file_if_present(
        &pearl_state_path(&vc.service.data_dir()),
        4 * 1024 * 1024,
        "pearl_state.json",
    )
    .ok()??;
    let state: PearlPersistedState = serde_json::from_slice(&bytes).ok()?;
    let mut cat = state.cached_catalog?;
    if cat.models.is_empty() {
        return None;
    }
    let sel_id = state.profile.selected_model_id.as_deref();
    cat.models.sort_by_key(|m| sel_id != Some(m.id.as_str()));
    Some(
        cat.models
            .iter()
            .take(24)
            .map(|m| {
                let sid = format!("pearl:{}", m.id);
                let sel = t.selected_route_id == "pearl"
                    && (t.selected_model_id.as_deref() == Some(sid.as_str())
                        || t.selected_model_id.as_deref() == Some(m.id.as_str()));
                let lbl = m
                    .input_usd_per_mtok
                    .filter(|v| v.is_finite() && *v >= 0.0)
                    .map_or_else(|| m.id.clone(), |v| format!("{} · ${v:.2}/1M", m.id));
                Opt {
                    id: format!("pick-pearl-{}", m.id),
                    lbl,
                    sel,
                    route: "pearl",
                    mid: sid,
                    name: m.id.clone(),
                    cloud: true,
                    tip: None,
                }
            })
            .collect(),
    )
}

fn route_models_el(
    t: &ConversationThread,
    r: &RouteCatalogDef,
    ok: bool,
    vc: &ChatViewCtx<'_>,
    ctx: &ChatCtx,
    cx: &App,
) -> AnyElement {
    match r.route_id {
        "local" => local_options(t, &vc.ws.local_models, ok, ctx, cx),
        "blackthorn" => {
            let live = vc.service.blackthorn_live_models();
            if live.is_empty() {
                let setup = ctx.btn(
                    "chat-picker-setup-blackthorn",
                    "Set up Blackthorn",
                    Btn::Ghost,
                    !ok,
                    |c, w, cx| c.deep_link("cloak://cloud/blackthorn", w, cx),
                );
                return opt_bar(static_opts(t, r), ok, ctx)
                    .child(setup)
                    .into_any_element();
            }
            let opts = live
                .into_iter()
                .map(|id| {
                    let (mid, name) = blackthorn_model_choice(&id);
                    let sel = t.selected_route_id == r.route_id
                        && (t.selected_model_id.as_deref() == Some(mid.as_str())
                            || (t.selected_model_id.is_none() && t.selected_model == name));
                    Opt {
                        id: format!("pick-{}-{mid}", r.route_id),
                        lbl: format!("{id} · Live"),
                        sel,
                        route: r.route_id,
                        mid,
                        name,
                        cloud: r.is_cloud,
                        tip: Some(id),
                    }
                })
                .collect();
            opt_bar(opts, ok, ctx).into_any_element()
        }
        "pearl" => {
            let opts = pearl_opts(t, vc).unwrap_or_else(|| static_opts(t, r));
            let refresh = ctx.nav_btn(
                "chat-picker-refresh-pearl",
                "Refresh Pearl Models",
                CloakDestination::Work {
                    sub: WorkSubRoute::Pearl,
                    item_id: None,
                },
            );
            opt_bar(opts, ok, ctx).child(refresh).into_any_element()
        }
        "boundless_x402" | "boundless_key" => {
            render_boundless_models(t, r.route_id, ok, vc, ctx, cx)
        }
        _ => opt_bar(static_opts(t, r), ok, ctx).into_any_element(),
    }
}

fn render_boundless_models(
    t: &ConversationThread,
    route: &'static str,
    ok: bool,
    vc: &ChatViewCtx<'_>,
    ctx: &ChatCtx,
    cx: &App,
) -> AnyElement {
    let ctx_c = ctx.clone();
    let inp = vc.chat_input.clone();
    let prev = t.id.clone();
    let handoff = matches!(t.selected_route_id.as_str(), "local" | "external_local");
    let sel = (t.selected_route_id == route)
        .then_some(t.selected_model_id.as_deref())
        .flatten();
    ctx.parent.read(cx).boundless_model_rows(
        ctx.parent.clone(),
        ok,
        sel,
        move |id, w, cx| {
            let par = ctx_c.parent.read(cx);
            if par.is_any_break_ui_active(cx)
                || par.session.read(cx).locked
                || inp.read(cx).is_composing()
            {
                return;
            }
            let draft = inp.read(cx).value().to_string();
            if handoff {
                ctx_c.saved_work.update(cx, |ed, cx| ed.sync(w, cx));
                let next = ctx_c.service.workspace_start_new_chat_for_route_with_id(
                    route,
                    Some(id),
                    id,
                    None,
                );
                if next.active_thread_id == prev {
                    return;
                }
                ctx_c.switch_thread(next.active_thread_id, w, cx);
                if !draft.is_empty() {
                    ctx_c
                        .saved_work
                        .update(cx, |ed, cx| ed.set_draft(draft, w, cx));
                }
            } else {
                let _ =
                    ctx_c
                        .service
                        .workspace_request_route_change_with_id(route, Some(id), id, true);
            }
            ctx_c.ui_set(cx, |u| u.s.picker_open = false);
            ctx_c.notify(cx);
        },
        cx,
    )
}

pub(crate) fn render_picker_brand_strip(
    t: &ConversationThread,
    group: &str,
    vc: &ChatViewCtx<'_>,
    cx: &App,
) -> Stateful<Div> {
    let ctx = vc.ctx();
    let active = t
        .locked_route
        .as_ref()
        .map_or(t.selected_route_id.as_str(), |l| l.route_id.as_str());
    let first_local = vc
        .ws
        .local_models
        .iter()
        .find(|m| m.running || (m.installed && m.runnable_on_host))
        .or_else(|| vc.ws.local_models.first());
    let btns = ROUTE_CATALOG
        .iter()
        .filter(|r| r.provider_group == group)
        .map(|r| {
            let ok = r.is_allowed(vc.sess.security_profile, vc.sess.offline_session_enforced);
            let target = if r.route_id == "local" {
                first_local.map(|m| (m.model_id.clone(), m.display_name.clone()))
            } else if r.route_id == "blackthorn"
                && let Some(m) = vc.service.blackthorn_live_models().into_iter().next()
            {
                Some(blackthorn_model_choice(&m))
            } else {
                r.models
                    .first()
                    .map(|m| (m.id.to_owned(), m.display_name.to_owned()))
            };
            let c = ctx.clone();
            let rid = r.route_id;
            let cloud = r.is_cloud;
            let mark = div()
                .when(!ok, |d| d.opacity(0.45))
                .child(chat_route_brand_mark(rid, 14.0, cx));
            marked_btn(
                format!("chat-picker-brand-{rid}"),
                mark,
                r.display_name,
                rid == active,
                !(ok && target.is_some()),
                move |_, _, cx| {
                    if let Some((mid, nm)) = target.as_ref() {
                        c.pick_route(rid, mid, nm, cloud, cx);
                    }
                },
            )
        });
    UiSurface::bar()
        .id("chat-picker-brand-strip")
        .px_2()
        .py_1p5()
        .gap_1p5()
        .rounded(px(8.))
        .bg(cx.theme().secondary)
        .border_1()
        .border_color(cx.theme().border)
        .children(btns)
}

pub(crate) fn render_two_part_route_picker(
    t: &ConversationThread,
    vc: &ChatViewCtx<'_>,
    cx: &App,
) -> Stateful<Div> {
    let ctx = vc.ctx();
    let grp = vc.ui.read(cx).picker_group;
    let has_local = vc
        .ws
        .local_models
        .iter()
        .any(|m| m.running || (m.installed && m.runnable_on_host));
    let ui_g = vc.ui.clone();
    let tabs = SectionTabs::choices("chat-picker-grp", GROUPS, grp, move |g, _, cx| {
        ui_g.update(cx, |u, cx| {
            u.picker_group = g;
            cx.notify();
        })
    });
    let done = ctx.ui_act("chat-picker-close", "Done", Btn::Ghost, |u| {
        u.s.picker_open = false
    });
    let cards = ROUTE_CATALOG
        .iter()
        .filter(|r| r.provider_group == grp)
        .map(|r| {
            let ok = r.is_allowed(vc.sess.security_profile, vc.sess.offline_session_enforced);
            let tags = r.privacy_tags.join(" · ");
            let meta = if ok && r.route_id == "blackthorn" {
                let port = vc.service.door_route_settings().blackthorn_port;
                format!("{tags} · http://127.0.0.1:{port}/v1")
            } else if ok {
                format!("{tags} · {}", r.destination_host)
            } else {
                format!("Blocked in current profile · {tags}")
            };
            let mut bx = inset_box(cx)
                .child(
                    UiSurface::bar()
                        .justify_between()
                        .child(UiSurface::heading_xs(r.display_name))
                        .child(UiSurface::quiet(meta, cx)),
                )
                .child(UiSurface::quiet(r.retention_summary, cx));
            if r.route_id == "local" && !has_local {
                let open = ctx.act(
                    "chat-picker-open-local-models",
                    "Open Local Models",
                    Btn::Ghost,
                    |c, w, cx| c.deep_link("cloak://local-models", w, cx),
                );
                let note = concat!(
                    "No local model installed yet. Download any curated model in ",
                    "Local → Models or import a GGUF file."
                );
                bx = bx.child(
                    UiSurface::bar()
                        .justify_between()
                        .child(UiSurface::quiet(note, cx).flex_1().min_w_0())
                        .child(open),
                );
            }
            bx.child(route_models_el(t, r, ok, vc, &ctx, cx))
        });
    let sub = Some(
        "Choose where inference runs. Changing routes after turn 1 starts a fresh chat.".into(),
    );
    UiSurface::titled_card(
        "chat-two-part-route-picker",
        "Models & providers",
        sub,
        Some(done.into_any_element()),
        cx,
    )
    .child(tabs)
    .child(
        v_flex()
            .id("chat-picker-routes-scroll")
            .max_h(px(260.))
            .gap_1p5()
            .overflow_y_scroll()
            .children(cards),
    )
}

pub(crate) fn render_route_lock_banner(
    t: &ConversationThread,
    vc: &ChatViewCtx<'_>,
    cx: &App,
) -> Option<Stateful<Div>> {
    let prompt = t.route_change_prompt.as_ref()?;
    let ctx = vc.ctx();
    let inp = vc.ui.read(cx).excerpt_input.clone();
    let mid = t.pending_route_switch_model_id.clone();
    let switching = t.pending_route_switch.is_some();
    let id = t.id.clone();
    let field = inp.clone();
    let dismiss = ctx.act(
        "chat-route-stay",
        if switching { "Stay here" } else { "Dismiss" },
        Btn::Ghost,
        move |c, w, cx| {
            c.service.workspace_dismiss_route_change(&id);
            field.update(cx, |s, cx| s.set_value("", w, cx));
            c.notify(cx);
        },
    );
    let mut col = UiSurface::col().id("chat-route-lock-banner").child(banner(
        NoticeTone::SecurityOrange,
        if switching {
            "Switch models?"
        } else {
            "Model unavailable"
        },
        Some(prompt.clone()),
        Some(dismiss.into_any_element()),
        cx,
    ));
    if let Some((next_r, next_m)) = t.pending_route_switch.clone() {
        let e_inp = inp.clone();
        let prev = t.id.clone();
        let go = ctx.act(
            "chat-route-lock-new-chat",
            "New chat",
            Btn::Primary,
            move |c, w, cx| {
                c.saved_work.update(cx, |e, cx| e.sync(w, cx));
                let ex = e_inp.read(cx).value().to_string();
                let next = c.service.workspace_start_new_chat_for_route_with_id(
                    &next_r,
                    mid.as_deref(),
                    &next_m,
                    Some(&ex),
                );
                if next.active_thread_id != prev {
                    c.switch_thread(next.active_thread_id, w, cx);
                } else {
                    c.notify(cx);
                }
            },
        );
        col = col.child(UiSurface::input_bar(
            "chat-route-lock-excerpt",
            Some(&inp),
            go,
        ));
    }
    Some(col)
}

fn start_offline_model_import(
    ctx: &ChatCtx,
    wid: String,
    inp: Entity<gpui_kit::component::input::InputState>,
    tid: Option<String>,
    pick_dis: bool,
    w: &mut Window,
    cx: &mut App,
) {
    let session = ctx.parent.read(cx).session.clone();
    let s = session.read(cx);
    if s.locked || pick_dis || ctx.parent.read(cx).is_any_break_ui_active(cx) {
        return;
    }
    let svc_gen = s.service_generation;
    if is_chat_model_importing(&wid, false, svc_gen, cx) {
        return;
    }
    let Some(cap_gen) = begin_chat_model_import(&wid, svc_gen, w, cx) else {
        return;
    };
    let w_par = ctx.parent.downgrade();
    let w_ui = ctx.ui.downgrade();
    let (wid_o, wp_o, wu_o) = (wid.clone(), w_par.clone(), w_ui.clone());
    ctx.ui.update(cx, |u, cx| {
        u.s.model_import_gen = cap_gen;
        u.s.model_import_session_sub =
            Some(cx.observe(&session, move |u: &mut ChatUiState, sess, cx| {
                let live = sess.read(cx);
                if (live.locked || live.service_generation != svc_gen)
                    && u.s.model_import_gen == cap_gen
                {
                    u.s.model_import_gen = 0;
                    let (wid_c, wu, wp) = (wid_o.clone(), wu_o.clone(), wp_o.clone());
                    cx.notify();
                    cx.defer(move |cx| {
                        finish_chat_model_import(&wid_c, cap_gen, cx);
                        let _ = wu.update(cx, |u, _| {
                            if u.s.model_import_gen == 0 {
                                u.s.model_import_session_sub = None;
                            }
                        });
                        let _ = wp.update(cx, |_, cx| cx.notify());
                    });
                }
            }));
        cx.notify();
    });
    ctx.notify(cx);
    let path = inp.read(cx).value().to_string();
    let path_bg = path.clone();
    let svc_bg = ctx.service.clone();
    let win_h = w.window_handle();
    let w_inp = inp.downgrade();
    cx.spawn(async move |cx| {
        let (res, svc_ok) = cx
            .background_executor()
            .spawn(async move {
                let r =
                    svc_bg.workspace_import_local_model(&path_bg, tid.as_deref(), Some(svc_gen));
                let ok = svc_bg
                    .snapshot()
                    .is_ok_and(|s| !s.locked && s.service_generation == svc_gen);
                (r, ok)
            })
            .await;
        let _ = cx.update_window(win_h, |_, w, cx| {
            finish_chat_model_import(&wid, cap_gen, cx);
            let valid = svc_ok
                && w_par
                    .read_with(cx, |v, cx| {
                        let s = v.session.read(cx);
                        !s.locked && s.service_generation == svc_gen
                    })
                    .unwrap_or(false);
            let matched = w_ui
                .update(cx, |u, cx| {
                    if u.s.model_import_gen != cap_gen {
                        return false;
                    }
                    u.s.model_import_session_sub = None;
                    if valid {
                        let msg = Format::pick(
                            res.is_ok(),
                            "Imported local model offline.",
                            concat!(
                                "Model path not found or unsupported — ",
                                "choose a .gguf file or MLX folder."
                            ),
                        );
                        if res.is_ok() {
                            u.s.show_model_import = false;
                        }
                        u.bump_gen_and_toast(msg);
                    }
                    cx.notify();
                    true
                })
                .unwrap_or(false);
            if matched && valid && res.is_ok() {
                let _ = w_inp.update(cx, |s, cx| {
                    if s.value().as_ref() == path.as_str() {
                        s.set_value("", w, cx);
                    }
                });
            }
            let _ = w_par.update(cx, |_, cx| cx.notify());
        });
    })
    .detach();
}

pub(crate) fn render_missing_model_card(vc: &ChatViewCtx<'_>, cx: &App) -> Stateful<Div> {
    let ctx = vc.ctx();
    let offline = vc.sess.offline_session_enforced;
    let rec = &vc.ws.missing_model_guidance;
    let ui = vc.ui.read(cx);
    let show_imp = ui.s.show_model_import;
    let imp_inp = ui.model_import_input.clone();
    let par = vc.parent.read(cx);
    let wid = par.window_id.clone();
    let in_break = par.is_any_break_ui_active(cx);
    let importing = is_chat_model_importing(&wid, vc.sess.locked, vc.sess.service_generation, cx);
    let tid = vc
        .ws
        .active_thread
        .as_deref()
        .map(|t| t.id.clone())
        .filter(|s| !s.is_empty())
        .or_else(|| (!vc.ws.active_thread_id.is_empty()).then(|| vc.ws.active_thread_id.clone()));

    let open = ctx
        .btn(
            "chat-missing-model-open-local",
            Format::pick(offline, "Offline", "Local Models"),
            Btn::Primary,
            offline,
            |c, w, cx| c.deep_link("cloak://local-models", w, cx),
        )
        .accessibility_label(Format::pick(
            offline,
            "Download blocked (Offline)",
            "Open Local Models to install",
        ))
        .tooltip(Format::pick(
            offline,
            "Downloads are off during Offline Session",
            "Open Local Models to install",
        ));
    let tog = ctx.ui_act(
        "chat-missing-model-import-toggle",
        Format::pick(show_imp, "Hide import", "Import…"),
        Btn::Ghost,
        |u| u.s.show_model_import = !u.s.show_model_import,
    );
    let mut card = UiSurface::titled_card(
        "chat-missing-model-card",
        "Set up a local model",
        None,
        Some(Btn::pair(open, tog).into_any_element()),
        cx,
    );
    if offline {
        card = card.child(UiSurface::quiet(rec.offline_blocked_reason, cx));
    }
    if show_imp {
        let pick_dis = vc.sess.locked || in_break;
        let imp_dis = pick_dis || importing;
        let tip = match (vc.sess.locked, importing, pick_dis) {
            (true, ..) => "Unlock Cloak to browse for a model",
            (_, true, _) => "Wait for the current model import to finish",
            (_, _, true) => "Disabled while BreakUI preview is active",
            _ => "Choose a local .gguf file or MLX folder",
        };
        let wid_b = wid.clone();
        let inp_b = imp_inp.clone();
        let inp_s = imp_inp.clone();
        let browse = ctx
            .btn(
                "chat-model-import-browse-btn",
                "Browse…",
                Btn::Ghost,
                imp_dis,
                move |c, w, cx| {
                    let s = c.parent.read(cx).session.read(cx).clone();
                    if !pick_dis
                        && !s.locked
                        && !is_chat_model_importing(&wid_b, s.locked, s.service_generation, cx)
                    {
                        let opts = PathPromptOptions {
                            files: true,
                            directories: true,
                            multiple: false,
                            prompt: Some("Choose a .gguf model file or MLX folder".into()),
                        };
                        c.prompt_path_into_input(opts, inp_b.clone(), w, cx);
                    }
                },
            )
            .accessibility_label("Browse for a .gguf model file or MLX folder")
            .tooltip(tip);
        let submit = ctx.btn(
            "chat-model-import-submit",
            Format::pick(importing, "Importing…", "Import offline"),
            Btn::Primary,
            imp_dis,
            move |c, w, cx| {
                start_offline_model_import(
                    c,
                    wid.clone(),
                    inp_s.clone(),
                    tid.clone(),
                    pick_dis,
                    w,
                    cx,
                );
            },
        );
        card = card.child(
            UiSurface::bar()
                .child(
                    Input::new(&imp_inp)
                        .id("chat-model-import-input")
                        .flex_1()
                        .min_w(px(140.)),
                )
                .child(browse)
                .child(submit),
        );
    }
    let expanded = ui.s.show_model_source;
    let source = ctx.ui_act(
        "chat-model-source",
        Format::pick(expanded, "Hide source", "Source"),
        Btn::Ghost,
        |u| u.s.show_model_source = !u.s.show_model_source,
    );
    let description = format!("{} · {}", rec.display_name, Format::bytes(rec.size_bytes));
    card = card.child(
        UiSurface::row_wrap()
            .child(UiSurface::quiet(description, cx))
            .child(source),
    );
    if !expanded {
        return card;
    }
    let detail = format!(
        "{} · {} · {} available",
        rec.model_id,
        rec.quant_label,
        Format::bytes(rec.available_disk_bytes)
    );
    card = card.child(UiSurface::quiet(detail, cx));
    if !rec.alternative_models.is_empty() {
        card = card.child(UiSurface::quiet(
            format!("Other models · {}", rec.alternative_models.join(" · ")),
            cx,
        ));
    }
    let url_box = inset_box(cx)
        .child(UiSurface::quiet(
            format!("Source URL ({}):", rec.sha256_prefix),
            cx,
        ))
        .child(
            div()
                .w_full()
                .min_w_0()
                .text_xs()
                .text_color(cx.theme().link)
                .child(rec.download_url.clone()),
        )
        .child(UiSurface::bar().child(CopySecretButton::labeled(
            "chat-missing-model-copy-url",
            "Copy full URL",
            rec.download_url.clone(),
            false,
        )));
    card.child(url_box)
}
