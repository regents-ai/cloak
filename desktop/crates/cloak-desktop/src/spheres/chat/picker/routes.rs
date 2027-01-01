use super::*;

pub(super) fn route_models_el(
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

pub(super) fn render_picker_brand_strip(
    t: &ConversationThread,
    group: &str,
    matched_routes: Option<&[&'static str]>,
    external: Option<&CompareSpec>,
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
        } else if r.route_id == "external_local" {
            external.map(|m| (m.model_id.clone(), m.display_name.clone()))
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
            rid == vc.route,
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
