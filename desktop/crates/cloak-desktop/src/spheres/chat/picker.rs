//! 2-part Cloud Provider / Model Picker covering all 20+1 routes, quick brand strip,
//! First-Turn Route Lock handoff banner, and Missing-Model inline guidance (`PRD §3.2, §4.1, §4.2, §7.3`).

mod compare;

use self::compare::{
    CompareSpec, PickerLive, blocked_reason, load_live, pick_spec, render_compare_strip,
    route_haystack, route_specs,
};
use super::state::{
    ChatUiState, banner, begin_chat_model_import, finish_chat_model_import, inset_box,
    is_chat_model_importing, marked_btn,
};
use super::{ChatCtx, ChatViewCtx, chat_route_brand_mark};
use crate::spheres::cloud::{CloudProviderKey, live_models_for_provider};
use crate::spheres::local::{
    ActiveModelDownload, blocked_download_reason, build_local_model_catalog_with_space,
    detect_host_hardware, direct_downloads_allowed, ensure_local_inputs, local_ui_entity,
    model_download_details, model_requirements, render_active_download_progress,
    render_inline_mode_switch_bar, render_wrapped_url_row,
};
use crate::state::AppSession;
use cloak_core::models::DEFAULT_HUGGINGFACE_BASE_URL;
use cloak_desktop_service::domains::workspace_agent::catalog::{
    MissingModelRecommendation, ROUTE_CATALOG, RouteCatalogDef,
};
use cloak_desktop_service::domains::workspace_agent::normalize_search_text;
use cloak_desktop_service::{ChatMode, ConversationThread, LocalPickerModel};
use cloak_platform::chrome::{CloakDestination, CloudSubRoute, LocalSubRoute};
use cloak_ui_kit::{Btn, Format, NoticeTone, SearchInput, SectionTabs, ThemeTokens, UiSurface};
use gpui_kit::component::{
    ActiveTheme as _, h_flex,
    input::{Input, InputState},
};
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

struct PickerBarCtx<'a> {
    searching: bool,
    compare_open: bool,
    live_cmp: &'a [(String, String)],
    live: &'a PickerLive,
    locked_or_break: bool,
    #[cfg(feature = "pack-work-markets")]
    tor_available: bool,
}

fn spec_bar(
    specs: &[&CompareSpec],
    blocked: Option<&'static str>,
    p: &PickerBarCtx<'_>,
    ctx: &ChatCtx,
    cx: &App,
) -> Div {
    UiSurface::bar().gap_1().children(specs.iter().map(|s| {
        let r = s.route;
        let k = if s.selected { Btn::Primary } else { Btn::Ghost };
        let (rid, m, n) = (r.route_id, s.model_id.clone(), s.display_name.clone());
        let dis = blocked.is_some() || p.locked_or_break;
        let pick_id = format!("pick-{rid}-{}", s.model_id);
        let mut b = ctx.btn(pick_id, s.chip_label.clone(), k, dis, move |ctx, w, cx| {
            pick_spec(ctx, rid, &m, &n, w, cx)
        });
        if let Some(tip) = blocked.map(str::to_owned).or_else(|| s.chip_tip.clone()) {
            b = b.tooltip(tip);
        }
        if !p.compare_open {
            return b.into_any_element();
        }
        let in_cmp = p
            .live_cmp
            .iter()
            .any(|(cr, cm)| cr == rid && cm == &s.model_id);
        let (cm, live_k) = (s.model_id.clone(), p.live_cmp.to_vec());
        let cmp = ctx
            .act(
                format!("pick-cmp-{rid}-{}", s.model_id),
                if in_cmp { "Remove" } else { "Compare" },
                Btn::Ghost,
                move |c, _, cx| c.ui_set(cx, |u| u.s.toggle_picker_compare(rid, &cm, &live_k)),
            )
            .accessibility_label(if in_cmp {
                format!(
                    "Remove {} on {} from comparison",
                    s.display_name, r.display_name
                )
            } else {
                format!("Compare {} on {}", s.display_name, r.display_name)
            });
        h_flex()
            .items_center()
            .max_w_full()
            .min_w_0()
            .flex_wrap()
            .rounded(px(ThemeTokens::RADIUS_INPUT))
            .border_1()
            .border_color(if in_cmp {
                cx.theme().primary
            } else {
                cx.theme().border
            })
            .child(b)
            .child(cmp)
            .into_any_element()
    }))
}

pub(super) fn local_badge(m: &LocalPickerModel) -> &'static str {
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

fn route_models_el(
    t: &ConversationThread,
    r: &'static RouteCatalogDef,
    specs: &[&CompareSpec],
    blocked: Option<&'static str>,
    p: &PickerBarCtx<'_>,
    ctx: &ChatCtx,
    cx: &App,
) -> AnyElement {
    let ok = blocked.is_none();
    match r.route_id {
        "local" => {
            let expanded = p.searching || ctx.ui.read(cx).s.show_model_catalog;
            let hidden = specs.iter().filter(|s| !s.visible_collapsed).count();
            let shown: Vec<&CompareSpec> = specs
                .iter()
                .copied()
                .filter(|s| expanded || s.visible_collapsed)
                .collect();
            spec_bar(&shown, blocked, p, ctx, cx)
                .id("chat-picker-live-local-models")
                .when(!p.searching && hidden > 0, |bar| {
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
        "blackthorn" => {
            let mut bar = spec_bar(specs, blocked, p, ctx, cx);
            if p.live.blackthorn.is_empty() {
                bar = bar.child(ctx.btn(
                    "chat-picker-setup-blackthorn",
                    "Set up Blackthorn",
                    Btn::Ghost,
                    !ok || p.locked_or_break,
                    |c, w, cx| {
                        c.navigate_from_picker(
                            CloakDestination::Cloud {
                                sub: CloudSubRoute::Blackthorn,
                            },
                            w,
                            cx,
                        )
                    },
                ));
            }
            bar.into_any_element()
        }
        "pearl" => {
            if ctx.ui.read(cx).s.picker_load.is_some() {
                return UiSurface::quiet("Loading Pearl models…", cx).into_any_element();
            }
            let pearl = &p.live.pearl;
            let notice = ctx.ui.read(cx).s.picker_pearl_notice.clone();
            let availability = if !cfg!(feature = "pack-work-markets") {
                "This build cannot refresh Pearl models."
            } else {
                match (pearl.models.is_some(), pearl.has_api_key) {
                    (true, true) => "Saved models · Refresh to check for updates.",
                    (true, false) => "Cached models · Add an API key to refresh.",
                    (false, true) => "Example model · Refresh to see your models.",
                    (false, false) => "Example model · Add an API key to see your models.",
                }
            };
            let mut bar = spec_bar(specs, blocked, p, ctx, cx);
            if !pearl.has_api_key && cfg!(feature = "pack-work-markets") {
                bar = bar.child(
                    ctx.btn(
                        "chat-picker-refresh-pearl",
                        "Set up Pearl",
                        Btn::Ghost,
                        p.locked_or_break,
                        |c, w, cx| {
                            c.navigate_from_picker(
                                CloakDestination::Cloud {
                                    sub: CloudSubRoute::Pearl,
                                },
                                w,
                                cx,
                            )
                        },
                    )
                    .tooltip("Save a Pearl API key in Cloud → Pearl"),
                );
            }
            #[cfg(feature = "pack-work-markets")]
            if pearl.has_api_key {
                let refreshing = ctx.ui.read(cx).s.pearl_refresh.busy;
                let tor_missing =
                    pearl.profile.as_ref().is_some_and(|pr| pr.via_tor) && !p.tor_available;
                let bad_endpoint = pearl
                    .profile
                    .as_ref()
                    .is_none_or(|pr| pr.resolved_base_url().is_err());
                let dis = refreshing || !ok || p.locked_or_break || tor_missing || bad_endpoint;
                let tip = if tor_missing {
                    "Start Tor to refresh Pearl models"
                } else if bad_endpoint {
                    "Save a valid Pearl endpoint in Cloud → Pearl"
                } else {
                    "Refresh your Pearl account catalog in place"
                };
                bar = bar.child(
                    ctx.btn(
                        "chat-picker-refresh-pearl",
                        Format::pick(refreshing, "Refreshing…", "Refresh Pearl Models"),
                        Btn::Ghost,
                        dis,
                        |c, _, cx| c.refresh_pearl_in_place(cx),
                    )
                    .tooltip(tip),
                );
                if tor_missing || bad_endpoint {
                    bar = bar.child(ctx.btn(
                        "chat-picker-manage-pearl",
                        "Pearl settings",
                        Btn::Ghost,
                        p.locked_or_break,
                        |c, w, cx| {
                            c.navigate_from_picker(
                                CloakDestination::Cloud {
                                    sub: CloudSubRoute::Pearl,
                                },
                                w,
                                cx,
                            )
                        },
                    ));
                }
            }
            UiSurface::col()
                .gap_1()
                .child(UiSurface::quiet(availability, cx))
                .when_some(notice, |col, msg| col.child(UiSurface::quiet(msg, cx)))
                .child(bar)
                .into_any_element()
        }
        "fluence" | "offrouter" => {
            let rid = r.route_id;
            let sub = if rid == "fluence" {
                CloudSubRoute::Fluence
            } else {
                CloudSubRoute::OffRouter
            };
            let shown: Vec<_> = specs
                .iter()
                .copied()
                .filter(|s| p.searching || s.visible_collapsed)
                .collect();
            spec_bar(&shown, blocked, p, ctx, cx)
                .child(ctx.btn(
                    format!("chat-picker-{rid}-models"),
                    if p.live.keyed_models(rid).is_empty() {
                        "Set up"
                    } else {
                        "All models"
                    },
                    Btn::Ghost,
                    !ok || p.locked_or_break,
                    move |c, w, cx| c.navigate_from_picker(CloakDestination::Cloud { sub }, w, cx),
                ))
                .into_any_element()
        }
        "tempo" | "boundless_x402" | "boundless_key"
            if specs.is_empty() || !(p.compare_open || p.searching) =>
        {
            let c = ctx.clone();
            let route = r.route_id;
            let sel = (t.selected_route_id == route)
                .then_some(t.selected_model_id.as_deref())
                .flatten();
            div()
                .id(format!("picker-catalog-{route}"))
                .child(ctx.parent.read(cx).boundless_model_rows(
                    ctx.parent.clone(),
                    route,
                    ok && !p.locked_or_break,
                    sel,
                    move |id, w, cx| pick_spec(&c, route, id, id, w, cx),
                    cx,
                ))
                .into_any_element()
        }
        _ => spec_bar(specs, blocked, p, ctx, cx).into_any_element(),
    }
}

fn render_picker_brand_strip(
    t: &ConversationThread,
    group: &str,
    matched_routes: Option<&[&'static str]>,
    vc: &ChatViewCtx<'_>,
    cx: &App,
) -> Option<Stateful<Div>> {
    let routes = ROUTE_CATALOG.iter().filter(|r| match matched_routes {
        Some(routes) => routes.contains(&r.route_id),
        None => r.provider_group == group,
    });
    // A single route already has its own model row.
    routes.clone().nth(1)?;
    let ctx = vc.ctx();
    let active = t
        .locked_route
        .as_ref()
        .map_or(t.selected_route_id.as_str(), |l| l.route_id.as_str());
    let first_local = vc
        .ws
        .local_models
        .iter()
        .find(|m| m.running || (m.installed && m.runnable_on_host));
    let btns = routes.map(|r| {
        let ok = r.is_allowed(vc.sess.security_profile, vc.sess.offline_session_enforced);
        let catalog = match r.route_id {
            "fluence" => Some(CloudProviderKey::Fluence),
            "offrouter" => Some(CloudProviderKey::OffRouter),
            _ => None,
        }
        .map(|key| live_models_for_provider(&vc.parent.read(cx).window_id, key, vc.sess, cx));
        let target = if matches!(r.route_id, "tempo" | "boundless_x402" | "boundless_key") {
            vc.parent
                .read(cx)
                .boundless_ui
                .catalog(r.route_id)
                .first()
                .map(|m| (m.id.clone(), m.id.clone()))
        } else if r.route_id == "local" {
            first_local.map(|m| (m.model_id.clone(), m.display_name.clone()))
        } else if r.route_id == "blackthorn"
            && let Some(m) = vc.service.blackthorn_live_models().into_iter().next()
        {
            Some(blackthorn_model_choice(&m))
        } else if let Some(models) = catalog.as_deref().filter(|list| !list.is_empty()) {
            models
                .iter()
                .find(|m| t.mode != ChatMode::Agent || m.tools != Some(false))
                .map(|m| (format!("{}:{}", r.route_id, m.id), m.display_name.clone()))
        } else {
            r.models
                .first()
                .map(|m| (m.id.to_owned(), m.display_name.to_owned()))
        };
        let c = ctx.clone();
        let rid = r.route_id;
        let setup_local = rid == "local" && first_local.is_none();
        let setup_cloud = catalog
            .filter(|_| target.is_none())
            .and_then(|_| CloudSubRoute::from_alias(rid));
        let mark = div()
            .when(!ok, |d| d.opacity(0.45))
            .child(chat_route_brand_mark(rid, 14.0, cx));
        marked_btn(
            format!("chat-picker-brand-{rid}"),
            mark,
            r.display_name,
            rid == active,
            !(ok && (setup_local || setup_cloud.is_some() || target.is_some())),
            move |_, w, cx| {
                if setup_local {
                    c.navigate_from_picker(
                        CloakDestination::Local {
                            sub: LocalSubRoute::Models,
                        },
                        w,
                        cx,
                    );
                } else if let Some(sub) = setup_cloud {
                    c.navigate_from_picker(CloakDestination::Cloud { sub }, w, cx);
                } else if let Some((mid, nm)) = target.as_ref() {
                    pick_spec(&c, rid, mid, nm, w, cx);
                }
            },
        )
    });
    Some(
        UiSurface::bar()
            .id("chat-picker-brand-strip")
            .px_2()
            .py_1p5()
            .gap_1p5()
            .rounded(px(8.))
            .bg(cx.theme().secondary)
            .border_1()
            .border_color(cx.theme().border)
            .children(btns),
    )
}

pub(crate) fn render_two_part_route_picker(
    t: &ConversationThread,
    vc: &ChatViewCtx<'_>,
    cx: &App,
) -> Stateful<Div> {
    let ctx = vc.ctx();
    let (grp, search_inp, compare_open, cmp_keys) = {
        let u = vc.ui.read(cx);
        (
            u.picker_group,
            u.picker_search_input.clone(),
            u.s.picker_compare_open,
            u.s.picker_compare.clone(),
        )
    };
    let locked_or_break = vc.sess.locked || vc.parent.read(cx).is_any_break_ui_active(cx);
    let raw_query = search_inp.read(cx).value().to_string();
    let query = normalize_search_text(&raw_query);
    let tokens: Vec<&str> = query.split_whitespace().collect();
    let searching = !tokens.is_empty();
    let live = load_live(vc, cx);
    let all_by_route: Vec<(&'static RouteCatalogDef, Vec<CompareSpec>)> = ROUTE_CATALOG
        .iter()
        .map(|r| (r, route_specs(t, r, vc, &live)))
        .collect();
    let live_cmp_specs: Vec<&CompareSpec> = cmp_keys
        .iter()
        .filter_map(|(rid, mid)| {
            all_by_route
                .iter()
                .find(|(r, _)| r.route_id == rid.as_str())
                .and_then(|(_, specs)| specs.iter().find(|s| s.model_id == *mid))
        })
        .take(2)
        .collect();
    let live_cmp_keys: Vec<(String, String)> = live_cmp_specs
        .iter()
        .map(|s| (s.route.route_id.to_owned(), s.model_id.clone()))
        .collect();
    let bar_ctx = PickerBarCtx {
        searching,
        compare_open,
        live_cmp: &live_cmp_keys,
        live: &live,
        locked_or_break,
        #[cfg(feature = "pack-work-markets")]
        tor_available: vc.sess.tor_available,
    };
    let has_local = !vc.ws.missing_local_model;
    let esc_inp = search_inp.clone();
    let esc_ctx = ctx.clone();
    let search_box =
        SearchInput::labeled("chat-picker-search", &search_inp, "Search models", None, cx)
            .id("chat-picker-search-wrap")
            .flex_1()
            .min_w(px(160.));
    let mk_clear = |id: &'static str, lbl: &'static str| {
        let inp = search_inp.clone();
        ctx.act(id, lbl, Btn::Ghost, move |_, w, cx| {
            inp.update(cx, |s, cx| s.set_value("", w, cx))
        })
    };
    let cmp_lbl = if live_cmp_specs.is_empty() {
        "Compare".to_owned()
    } else {
        format!("Compare ({}/2)", live_cmp_specs.len())
    };
    let cmp_toggle = ctx.ui_act(
        "chat-picker-cmp-toggle",
        cmp_lbl,
        Btn::active_kind(compare_open),
        |u| u.s.picker_compare_open = !u.s.picker_compare_open,
    );
    let ui_g = vc.ui.clone();
    let tabs = SectionTabs::choices("chat-picker-grp", GROUPS, grp, move |g, _, cx| {
        ui_g.update(cx, |u, cx| {
            u.picker_group = g;
            cx.notify();
        })
    });
    let done = ctx.act("chat-picker-close", "Done", Btn::Ghost, move |c, w, cx| {
        c.close_picker(w, cx);
    });
    let mut cards: Vec<AnyElement> = Vec::new();
    let mut matched_routes: Vec<&'static str> = Vec::new();
    for (r_ref, specs) in &all_by_route {
        let r = *r_ref;
        if !searching && r.provider_group != grp {
            continue;
        }
        let hay = searching.then(|| route_haystack(r));
        let matched: Vec<&CompareSpec> = specs
            .iter()
            .filter(|s| {
                hay.as_ref()
                    .is_none_or(|h| s.matches(h, &tokens, live.blackthorn_port))
            })
            .collect();
        if searching
            && matched.is_empty()
            && (!specs.is_empty()
                || !tokens
                    .iter()
                    .all(|tok| hay.as_deref().unwrap_or_default().contains(tok)))
        {
            continue;
        }
        matched_routes.push(r.route_id);
        let blocked = blocked_reason(
            r,
            vc.sess.security_profile,
            vc.sess.offline_session_enforced,
        );
        let tags = r.privacy_tags.join(" · ");
        let meta = if let Some(reason) = blocked {
            format!("{reason} · {tags}")
        } else if r.route_id == "blackthorn" {
            format!("{tags} · http://127.0.0.1:{}/v1", live.blackthorn_port)
        } else {
            format!("{tags} · {}", r.destination_host)
        };
        let heading = if searching {
            format!("{} · {}", r.display_name, r.provider_group)
        } else {
            r.display_name.to_owned()
        };
        let mut bx = inset_box(cx)
            .child(
                UiSurface::bar()
                    .justify_between()
                    .child(UiSurface::heading_xs(heading).min_w_0().max_w_full())
                    .child(UiSurface::quiet(meta, cx).min_w_0().max_w_full()),
            )
            .child(UiSurface::quiet(r.retention_summary, cx));
        if r.route_id == "local" && !has_local {
            let offline = vc.sess.offline_session_enforced;
            bx = bx.child(
                UiSurface::row_wrap()
                    .child(UiSurface::quiet("Choose a model on this device.", cx))
                    .child(ctx.btn(
                        "chat-picker-open-local-models",
                        "Local Models",
                        Btn::Ghost,
                        vc.sess.locked,
                        |c, w, cx| {
                            c.navigate_from_picker(
                                CloakDestination::Local {
                                    sub: LocalSubRoute::Models,
                                },
                                w,
                                cx,
                            )
                        },
                    ))
                    .when(!offline, |row| {
                        row.child(ctx.btn(
                            "chat-picker-open-engines",
                            "Local Servers",
                            Btn::Ghost,
                            vc.sess.locked,
                            |c, w, cx| {
                                c.navigate_from_picker(
                                    CloakDestination::Local {
                                        sub: LocalSubRoute::Engines,
                                    },
                                    w,
                                    cx,
                                )
                            },
                        ))
                    }),
            );
        }
        bx = bx.child(route_models_el(t, r, &matched, blocked, &bar_ctx, &ctx, cx));
        cards.push(bx.into_any_element());
    }
    if searching && cards.is_empty() {
        let reset = mk_clear("chat-picker-search-reset", "Clear search");
        cards.push(
            inset_box(cx)
                .id("chat-picker-search-empty")
                .child(
                    UiSurface::bar()
                        .justify_between()
                        .child(UiSurface::quiet(
                            format!(
                                "No models or providers match \"{}\".",
                                Format::end_truncate(raw_query.trim(), 48)
                            ),
                            cx,
                        ))
                        .child(reset),
                )
                .into_any_element(),
        );
    }
    let brand_strip = render_picker_brand_strip(
        t,
        grp,
        searching.then_some(matched_routes.as_slice()),
        vc,
        cx,
    );
    let cmp_strip = render_compare_strip(
        compare_open,
        &live_cmp_specs,
        live.blackthorn_port,
        vc,
        locked_or_break,
        &ctx,
        cx,
    );
    let results = gpui_kit::component::v_flex()
        .id("chat-picker-results-scroll")
        .flex_1()
        .min_h_0()
        .w_full()
        .min_w_0()
        .gap_1p5()
        .overflow_y_scroll()
        .when_some(brand_strip, |c, el| c.child(el))
        .when_some(cmp_strip, |c, el| c.child(el))
        .children(cards);
    UiSurface::titled_card(
        "chat-two-part-route-picker",
        "Models & providers",
        None,
        Some(done.into_any_element()),
        cx,
    )
    .flex_1()
    .min_h_0()
    .overflow_hidden()
    .capture_key_down(move |ev: &KeyDownEvent, w, cx| {
        let k = &ev.keystroke;
        if k.key == "escape"
            && !k.modifiers.platform
            && !k.modifiers.control
            && !k.modifiers.alt
            && !k.modifiers.shift
            && !esc_inp.read(cx).is_composing()
        {
            if esc_inp.read(cx).value().is_empty() {
                esc_ctx.close_picker(w, cx);
            } else {
                esc_inp.update(cx, |s, cx| s.set_value("", w, cx));
            }
            cx.stop_propagation();
        }
    })
    .child(
        UiSurface::bar()
            .flex_shrink_0()
            .gap_1p5()
            .child(search_box)
            .child(cmp_toggle),
    )
    .when(!searching, |c| c.child(div().flex_shrink_0().child(tabs)))
    .when(searching, |c| {
        c.child(
            UiSurface::quiet("Searching all provider groups · Esc clears search", cx)
                .flex_shrink_0(),
        )
    })
    .child(results)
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
                    e_inp.update(cx, |s, cx| s.set_value("", w, cx));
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
                        u.s.status_toast = Some(msg.into());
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

fn open_local_from_chat(sub: LocalSubRoute, c: &ChatCtx, w: &mut Window, cx: &mut App) {
    c.parent.update(cx, |ws, cx| {
        ws.navigate_with_return(
            "Chat",
            CloakDestination::Chat { item_id: None },
            CloakDestination::Local { sub },
            w,
            cx,
        );
    });
}

#[derive(IntoElement)]
struct MissingModelCard {
    ctx: ChatCtx,
    guidance: MissingModelRecommendation,
    sess: AppSession,
    show_imp: bool,
    show_details: bool,
    imp_inp: Entity<InputState>,
    wid: String,
    in_break: bool,
    importing: bool,
    tid: Option<String>,
}

impl RenderOnce for MissingModelCard {
    fn render(self, _w: &mut Window, cx: &mut App) -> impl IntoElement {
        let parent = self.ctx.parent.clone();
        parent.update(cx, |ws, cx| {
            let ui_ent = local_ui_entity(&self.wid, cx);
            if !self.sess.locked && !self.in_break && !ui_ent.read(cx).local_models_dir_scanned {
                ws.refresh_local_models_disk_status(cx);
            }
            let (observed, active_dl, active_dl_name, active_dl_url, blocked_label, model_notice) = {
                let ui = ui_ent.read(cx);
                (
                    ui.observed_model_statuses.clone(),
                    ui.active_download.as_ref().map(ActiveModelDownload::view),
                    ui.active_download.as_ref().map(|a| a.display_name.clone()),
                    ui.active_download
                        .as_ref()
                        .and_then(|a| a.spec.files.first())
                        .map(|f| f.download_url(DEFAULT_HUGGINGFACE_BASE_URL)),
                    ui.blocked_download_label.clone(),
                    ui.model_download_notice.clone(),
                )
            };
            let hw = detect_host_hardware();
            let host_models = ws.host_readonly.read(cx).host.local_models.clone();
            let free = self.guidance.available_disk_bytes;
            let rec = build_local_model_catalog_with_space(&host_models, &observed, &hw, free)
                .into_iter()
                .find(|m| m.recommended_for_host);
            let online_ok = direct_downloads_allowed(
                self.sess.security_profile,
                self.sess.offline_session_enforced,
            );
            let blocked_reason = blocked_download_reason(
                self.sess.security_profile,
                self.sess.offline_session_enforced,
            );
            let rec_active = active_dl.as_ref().filter(|a| {
                rec.as_ref()
                    .is_some_and(|r| a.matches_model(&r.id, r.pinned_catalog_id.as_deref()))
            });
            let other_active = active_dl.as_ref().filter(|_| rec_active.is_none());

            let dl_btn = rec.as_ref().filter(|r| {
                rec_active.is_some() || r.installed || (online_ok && r.pinned_catalog_id.is_some())
            }).map(|r| {
                let (rec_id, rec_name) = (r.id.clone(), r.display_name.clone());
                let is_cancelling = rec_active.is_some_and(|a| a.cancelling);
                let disk_shortfall = r.disk_shortfall(free).unwrap_or(0);
                let blocked_disk = !r.installed && rec_active.is_none() && disk_shortfall > 0;
                let disabled = self.sess.locked || self.in_break || is_cancelling || blocked_disk
                    || (rec_active.is_none() && (r.installed || other_active.is_some()));
                let label = if is_cancelling {
                    "Cancelling…"
                } else if rec_active.is_some() {
                    "Cancel"
                } else if r.installed {
                    "Installed"
                } else if r.has_partials {
                    "Resume"
                } else {
                    "Download"
                };
                let kind = if disabled { Btn::Ghost } else { Btn::Primary };
                let tip: SharedString = if self.sess.locked {
                    "Unlock Cloak to download a local model".into()
                } else if self.in_break {
                    "Disabled while BreakUI preview is active".into()
                } else if r.installed {
                    "Model files are already present on disk".into()
                } else if rec_active.is_some() {
                    "Cancel active download (verified bytes stay on disk for resume)".into()
                } else if other_active.is_some() {
                    "Wait for or cancel the active download first".into()
                } else if blocked_disk {
                    let need_gb = disk_shortfall.div_ceil(100_000_000) as f64 / 10.0;
                    format!(
                        "Not enough free disk space. Free {need_gb:.1} GB more to download."
                    )
                    .into()
                } else {
                    format!("Download {} ({:.1} GB)", r.display_name, r.download_gb).into()
                };
                Btn::of(
                    "chat-missing-model-download",
                    label,
                    kind,
                    disabled,
                    cx.listener(move |this, _, w, cx| {
                        if this.session.read(cx).locked || this.is_any_break_ui_active(cx) {
                            return;
                        }
                        ensure_local_inputs(&this.window_id, w, cx);
                        this.handle_model_download_click(&rec_id, &rec_name, cx);
                    }),
                )
                .tooltip(tip)
            });
            let open = self.ctx.btn(
                "chat-missing-model-open-local", "Local Models", Btn::Ghost, self.sess.locked,
                |c, w, cx| open_local_from_chat(LocalSubRoute::Models, c, w, cx),
            );
            let tog = self.ctx.ui_act(
                "chat-missing-model-import-toggle",
                Format::pick(self.show_imp, "Hide import", "Import…"),
                if dl_btn.is_none() && !self.show_imp { Btn::Primary } else { Btn::Ghost },
                |u| u.s.show_model_import = !u.s.show_model_import,
            );
            let actions = UiSurface::row_wrap()
                .children(dl_btn)
                .child(tog)
                .child(open)
                .when(!self.sess.offline_session_enforced, |row| row.child(self.ctx.btn(
                    "chat-missing-model-open-engines", "Local Servers", Btn::Ghost, self.sess.locked,
                    |c, w, cx| open_local_from_chat(LocalSubRoute::Engines, c, w, cx),
                )))
                .into_any_element();
            let mut card = UiSurface::titled_card(
                "chat-missing-model-card",
                "Set up a local model",
                None,
                Some(actions),
                cx,
            );

            if let Some(dl) = other_active {
                let name = active_dl_name.unwrap_or_else(|| dl.spec_id.clone());
                let cancel = Btn::of(
                    "chat-missing-model-other-cancel",
                    Format::pick(dl.cancelling, "Cancelling…", "Cancel"),
                    Btn::Ghost,
                    self.sess.locked || self.in_break || dl.cancelling,
                    cx.listener(|this, _, _, cx| this.cancel_active_model_download(cx)),
                );
                let mut active_box = inset_box(cx)
                    .child(
                        UiSurface::bar()
                            .justify_between()
                            .child(UiSurface::heading_xs(format!("Downloading {name}")))
                            .child(cancel),
                    )
                    .child(render_active_download_progress(dl, cx));
                if let Some(url) = active_dl_url.as_deref() {
                    active_box = active_box.child(render_wrapped_url_row(
                        "chat-missing-model-active-url",
                        "Download source",
                        url,
                        cx,
                    ));
                }
                card = card.child(active_box);
            }

            let details_btn = self.ctx.ui_act(
                "chat-model-source",
                Format::pick(self.show_details, "Hide details", "Details"),
                Btn::Ghost,
                |u| u.s.show_model_source = !u.s.show_model_source,
            )
            .accessibility_label(Format::pick(self.show_details, "Hide model details", "Show model details"));
            let (summary, label, url) = if let Some(r) = rec.as_ref() {
                let label = Format::pick(r.pinned_catalog_id.is_some(), "Download source", "Model repo (manual import)");
                let summary = format!(
                    "{} · {:.1} GB download · {:.1} GB memory to run · {}",
                    r.display_name,
                    r.download_gb,
                    r.working_memory_gb,
                    r.fit_label(hw.ram_gib, free)
                );
                (summary, label, &r.download_url)
            } else {
                let summary = format!("{} · {} download", self.guidance.display_name, Format::bytes(self.guidance.size_bytes));
                (summary, "Download source", &self.guidance.download_url)
            };
            card = card.child(UiSurface::row_wrap()
                .child(UiSurface::quiet(summary, cx).min_w_0().max_w_full())
                .child(details_btn));
            if let Some(r) = rec.as_ref() {
                card = card.children(model_download_details(r, rec_active, cx));
            }
            if self.show_details {
                card = card.child(render_wrapped_url_row("chat-missing-model-url", label, url, cx));
            }

            let rec_installed = rec.as_ref().is_some_and(|r| r.installed);
            if !online_ok && !rec_installed && active_dl.is_none() {
                if self.sess.locked || self.in_break || (!self.show_details && blocked_label.is_none()) {
                    card = card.child(UiSurface::quiet(blocked_reason.clone(), cx));
                } else {
                    let target = blocked_label.as_deref().unwrap_or_else(|| {
                        rec.as_ref()
                            .filter(|r| r.pinned_catalog_id.is_some())
                            .map_or("Local model downloads", |r| r.display_name.as_str())
                    });
                    card = card.child(render_inline_mode_switch_bar(
                        "chat-missing-model-mode-switch",
                        target,
                        self.sess.security_profile,
                        self.sess.offline_session_enforced,
                        cx,
                    ));
                }
            }

            if active_dl.is_none()
                && let Some(notice) = model_notice.filter(|n| online_ok || n != &blocked_reason)
            {
                let dismiss = Btn::close_icon(
                    "chat-missing-model-notice-dismiss",
                    "Dismiss model notice",
                    12.,
                    cx.listener(|this, _, _, cx| {
                        this.update_local_ui(cx, |s| s.model_download_notice = None);
                    }),
                );
                card = card.child(
                    UiSurface::bar()
                        .id("chat-missing-model-notice")
                        .justify_between()
                        .child(UiSurface::quiet(notice, cx).flex_1().min_w_0())
                        .child(dismiss),
                );
            }

            if self.show_imp {
                let pick_dis = self.sess.locked || self.in_break;
                let imp_dis = pick_dis || self.importing;
                let tip = match (self.sess.locked, self.importing, pick_dis) {
                    (true, ..) => "Unlock Cloak to browse for a model",
                    (_, true, _) => "Wait for the current model import to finish",
                    (_, _, true) => "Disabled while BreakUI preview is active",
                    _ => "Choose a local .gguf file or MLX folder",
                };
                let wid_b = self.wid.clone();
                let wid_s = self.wid.clone();
                let inp_b = self.imp_inp.clone();
                let inp_s = self.imp_inp.clone();
                let tid_s = self.tid.clone();
                let browse = self
                    .ctx
                    .btn(
                        "chat-model-import-browse-btn",
                        "Browse…",
                        Btn::Ghost,
                        imp_dis,
                        move |c, w, cx| {
                            let s = c.parent.read(cx).session.read(cx).clone();
                            if !pick_dis
                                && !s.locked
                                && !is_chat_model_importing(
                                    &wid_b,
                                    s.locked,
                                    s.service_generation,
                                    cx,
                                )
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
                let submit = self.ctx.btn(
                    "chat-model-import-submit",
                    Format::pick(self.importing, "Importing…", "Import offline"),
                    Btn::Primary,
                    imp_dis,
                    move |c, w, cx| {
                        start_offline_model_import(
                            c,
                            wid_s.clone(),
                            inp_s.clone(),
                            tid_s.clone(),
                            pick_dis,
                            w,
                            cx,
                        );
                    },
                );
                card = card.child(
                    UiSurface::bar()
                        .child(
                            Input::new(&self.imp_inp)
                                .id("chat-model-import-input")
                                .flex_1()
                                .min_w(px(140.)),
                        )
                        .child(browse)
                        .child(submit),
                );
            }

            if self.show_details {
                let avail = match free {
                    None => "Disk space unavailable".into(),
                    Some(bytes) => format!("{:.1} GB free on disk", bytes as f64 / 1e9),
                };
                let detail = match rec.as_ref() {
                    Some(r) => format!(
                        "{} · {} · {} · {} GB RAM on this device ({}) · {}",
                        r.id, r.license, model_requirements(r), hw.ram_gib, hw.gpu_backend, avail
                    ),
                    None => format!(
                        "{} · {} · {}",
                        self.guidance.model_id, self.guidance.quant_label, avail
                    ),
                };
                card = card.child(UiSurface::quiet(detail, cx));
                if let Some(r) = rec.as_ref()
                    && !r.summary.is_empty()
                {
                    card = card.child(UiSurface::quiet(r.summary.clone(), cx));
                } else if !self.guidance.alternative_models.is_empty() {
                    card = card.child(UiSurface::quiet(
                        format!(
                            "Other models · {}",
                            self.guidance.alternative_models.join(" · ")
                        ),
                        cx,
                    ));
                }
            }
            card
        })
    }
}

pub(crate) fn render_missing_model_card(vc: &ChatViewCtx<'_>, cx: &App) -> impl IntoElement {
    let ui = vc.ui.read(cx);
    let par = vc.parent.read(cx);
    let wid = par.window_id.clone();
    let tid = vc
        .ws
        .active_thread
        .as_deref()
        .map(|t| t.id.clone())
        .filter(|s| !s.is_empty())
        .or_else(|| (!vc.ws.active_thread_id.is_empty()).then(|| vc.ws.active_thread_id.clone()));
    MissingModelCard {
        ctx: vc.ctx(),
        guidance: vc.ws.missing_model_guidance.clone(),
        sess: vc.sess.clone(),
        show_imp: ui.s.show_model_import,
        show_details: ui.s.show_model_source,
        imp_inp: ui.model_import_input.clone(),
        in_break: par.is_any_break_ui_active(cx),
        importing: is_chat_model_importing(&wid, vc.sess.locked, vc.sess.service_generation, cx),
        wid,
        tid,
    }
}
