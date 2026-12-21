//! Main Regents sphere UI shell powered by `shared_integration` (`SearchableGallery`) & `cloak-ui-kit`.

use std::rc::Rc;

use cloak_ui_kit::{
    BrandMark, BreakUiHarness, BreakUiMode, Btn, CatalogWorkbench, EmptyState, Format,
    LedgerWorkbench, LucideIcon, NavRow, NoticeTone, PostureBanner, SectionTabs, SidebarShell,
    UiSurface, VirtualList,
};
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, h_flex, input::Input, v_flex, v_virtual_list,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::spheres::shared_integration::{REGENTS_ONLINE_BADGE, integration_posture_banner};
use crate::state::{AppSession, gallery};
use crate::workspace::LayoutTier;

use super::schema::{
    REGENTS_PRODUCTS, RegentsProductSpec, RegentsResultItem, RegentsSlug, regents_online_allowed,
};
use super::state::RegentsWorkbenchView;

impl Render for RegentsWorkbenchView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let sess = self.session.read(cx).clone();
        self.sync_session_posture(&sess, cx);
        self.ensure_mounted(window, cx);
        let break_mode = self.break_ui_mode(cx);
        let online = regents_online_allowed(sess.security_profile, sess.offline_session_enforced);
        let compact =
            LayoutTier::from_viewport(window.viewport_size().width, window.rem_size()).is_narrow();
        let rem_scale = (f32::from(window.rem_size()) / 16.0).max(1.0);

        let mut notices: Vec<AnyElement> = Vec::new();
        if break_mode != BreakUiMode::Normal {
            notices.push(
                BreakUiHarness::preview_banner(
                    break_mode,
                    "Showing synthetic preview results — switch to Live for real state.",
                    cx,
                )
                .into_any_element(),
            );
        }
        if !online {
            notices.push(
                integration_posture_banner(
                    REGENTS_ONLINE_BADGE,
                    NoticeTone::SecurityOrange,
                    "Offline or Local only active — public Regents lookups are paused",
                    "Local SIWA identities, Defend records, drafts, and offline Phone \
                     Companion stay available.",
                    None,
                    cx,
                )
                .into_any_element(),
            );
        }
        for (tone, msg) in [
            (NoticeTone::ErrorRed, &self.error_notice),
            (NoticeTone::InfoBlue, &self.status_notice),
        ] {
            if let Some(m) = msg.as_ref() {
                notices.push(
                    PostureBanner::new(tone, m.clone())
                        .render(cx)
                        .into_any_element(),
                );
            }
        }
        if let Some(prompt) = self.staged_ask_prompt.clone() {
            notices.push(
                PostureBanner::new(
                    NoticeTone::Neutral,
                    "Staged Local Chat prompt (data-only quote; active Chat draft untouched)",
                )
                .body(Format::end_truncate(&prompt, 120))
                .render(cx)
                .into_any_element(),
            );
        }
        if let Some(url) = self.pending_external_url.clone() {
            notices.push(
                self.render_external_browser_confirm(&url, &sess, online, cx)
                    .into_any_element(),
            );
        }
        if self.agents_modal_open {
            notices.push(self.render_agents_modal(&sess, cx).into_any_element());
        }

        let mut wb = LedgerWorkbench::new("regents-workbench-shell", "regents-main-pane", compact)
            .sidebar(self.render_product_rail(cx))
            .compact_bar(self.render_compact_slug_bar(cx))
            .header(self.render_product_header(&sess, online, cx))
            .notices(notices);

        wb = match self.active_slug {
            RegentsSlug::Gallery => wb.child(self.render_all_apps_gallery(&sess, online, cx)),
            RegentsSlug::Mobile => wb.child(self.render_phone_companion_card(&sess, cx)).child(
                self.render_product_results_section(break_mode, online, compact, rem_scale, cx),
            ),
            _ => {
                let mut w = wb.child(self.render_product_controls(online, cx));
                if self.editing_draft {
                    w = w.child(self.render_local_draft_editor(cx));
                }
                w = w.child(
                    self.render_product_results_section(break_mode, online, compact, rem_scale, cx),
                );
                if self.active_slug == RegentsSlug::Techtree {
                    w = w.child(self.render_regents_account_card(&sess, cx));
                }
                w
            }
        };
        if self.active_slug != RegentsSlug::Siwa {
            wb = wb.footer(self.render_ask_agent_footer(cx));
        }
        wb.render()
    }
}

impl RegentsWorkbenchView {
    fn render_compact_slug_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let items = REGENTS_PRODUCTS.map(|s| (s.slug, s.display_title));
        let weak = cx.weak_entity();
        SectionTabs::compact(
            "regents-compact-slugs",
            "regents-cslug",
            &items,
            self.active_slug,
            move |slug, w, cx| {
                let _ = weak.update(cx, |this, cx| this.select_slug(slug, w, cx));
            },
        )
        .map(cloak_ui_kit::SectionTabs::horizontal_scroll)
    }

    fn render_product_rail(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let mut shell = SidebarShell::new("regents-product-rail")
            .width(204.0)
            .header_with_mark(BrandMark::crown_tile(0x0A84FF, 22.0), "Regents");
        let mut current_group: Option<&'static str> = None;
        let mut bucket: Vec<AnyElement> = Vec::new();
        for spec in REGENTS_PRODUCTS.iter() {
            if let Some(group) = spec.sidebar_group {
                if !bucket.is_empty() {
                    shell = shell.section(current_group, std::mem::take(&mut bucket), cx);
                }
                current_group = Some(group);
            }
            let target = spec.slug;
            bucket.push(
                NavRow::new(
                    format!("regents-slug-{}", spec.slug_str),
                    spec.display_title,
                    cx.listener(move |this, _, w, cx| this.select_slug(target, w, cx)),
                )
                .icon(BrandMark::crown(15.0, rgb(spec.accent_hex).into()))
                .selected(self.active_slug == target)
                .render(cx)
                .into_any_element(),
            );
        }
        if !bucket.is_empty() {
            shell = shell.section(current_group, bucket, cx);
        }
        shell.render(cx)
    }

    fn product_heading(spec: &RegentsProductSpec, in_gallery: bool, cx: &App) -> Div {
        let (size, title, subtitle) = if in_gallery {
            (
                30.0,
                UiSurface::heading_sm(spec.display_title),
                Format::pick(
                    spec.local_only_capable,
                    "Available offline",
                    "Public lookup",
                ),
            )
        } else {
            (
                34.0,
                div().text_lg().font_semibold().child(spec.display_title),
                spec.detail,
            )
        };
        h_flex()
            .min_w_0()
            .gap_2p5()
            .when_else(
                in_gallery,
                |r| r.w_full(),
                |r| r.flex_1().min_w(px(224.)).max_w_full(),
            )
            .child(BrandMark::crown_tile(spec.accent_hex, size))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .when(!in_gallery, |c| c.gap_0p5())
                    .child(title)
                    .child(UiSurface::quiet(subtitle, cx)),
            )
    }

    pub(super) fn stage_external_url(&mut self, url: &str, cx: &mut Context<Self>) {
        self.pending_external_url = Some(url.to_owned());
        cx.notify();
    }

    fn render_product_header(
        &self,
        sess: &AppSession,
        online: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let spec = self.active_slug.spec();
        UiSurface::bar()
            .id("regents-product-header")
            .gap_3()
            .items_start()
            .justify_between()
            .child(Self::product_heading(spec, false, cx))
            .child(Btn::pair(
                Btn::of(
                    "regents-open-agents-modal",
                    "Regents Agents…",
                    Btn::Primary,
                    sess.locked && !self.agents_modal_open,
                    cx.listener(|this, _, w, cx| {
                        if this.agents_modal_open {
                            this.close_agents_modal(w, cx);
                        } else {
                            this.agents_modal_open = true;
                        }
                        cx.notify();
                    }),
                ),
                Btn::view(
                    "regents-open-web",
                    format!("Open {} ↗", spec.display_title),
                    Btn::Ghost,
                    !online || sess.locked,
                    move |this, cx| this.stage_external_url(spec.web_url, cx),
                    cx,
                ),
            ))
    }

    fn render_external_browser_confirm(
        &self,
        url: &str,
        sess: &AppSession,
        online: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let approved = cloak_core::regents_work::valid_url(url);
        let url_owned = url.to_owned();
        let confirm = Btn::view(
            "regents-ext-confirm",
            "Open in Browser",
            Btn::Primary,
            !approved || !online || sess.locked,
            move |this, cx| {
                if this.pending_external_url.as_ref() != Some(&url_owned) {
                    return;
                }
                this.pending_external_url = None;
                if approved && super::browser_session_allowed(&this.service) {
                    cx.open_url(&url_owned);
                    this.error_notice = None;
                } else {
                    this.error_notice = Some("This link is unavailable in this session.".into());
                }
                cx.notify();
            },
            cx,
        );
        let cancel = Btn::v_ghost(
            "regents-ext-cancel",
            "Cancel",
            |this, cx| {
                this.pending_external_url = None;
                cx.notify();
            },
            cx,
        );
        PostureBanner::new(
            NoticeTone::InfoBlue,
            Format::pick(
                approved,
                "Open this link in your browser?",
                "This link isn’t an approved Regents destination.",
            ),
        )
        .body("Verify the destination URL before opening your system browser.")
        .render(cx)
        .id("regents-external-url-confirm")
        .child(UiSurface::selectable_mono(
            "regents-external-url-text",
            url.to_owned(),
            cx,
        ))
        .child(UiSurface::row_wrap().child(confirm).child(cancel))
    }

    fn render_all_apps_gallery(
        &self,
        sess: &AppSession,
        online: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let pins = self
            .workspace
            .read_with(cx, |ws, cx| ws.command_wheel_state(cx).pinned_sphere_apps)
            .unwrap_or_default();
        let mut apps: Vec<_> = REGENTS_PRODUCTS
            .iter()
            .filter(|p| p.slug != RegentsSlug::Gallery)
            .map(|p| (p, format!("regents.{}", p.slug_str)))
            .collect();
        apps.sort_by_key(|(_, key)| !pins.contains(key));
        let cards: Vec<(String, Stateful<Div>)> = apps
            .into_iter()
            .map(|(spec, key)| {
                let target = spec.slug;
                let (card, actions) = gallery::card(
                    UiSurface::card(format!("regents-card-box-{}", spec.slug_str), cx),
                    self.workspace.clone(),
                    (&pins, key),
                    spec.display_title,
                    (format!("regents-card-{}", spec.slug_str), "Open"),
                    cx,
                    move |this, w, cx| this.select_slug(target, w, cx),
                );
                let web_url = spec.web_url;
                let website = gallery::icon(
                    format!("regents-website-{}", spec.slug_str),
                    format!("Review {} website", spec.display_title),
                    LucideIcon::ArrowUpRight,
                )
                .disabled(!online || sess.locked)
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.stage_external_url(web_url, cx);
                }));
                let tile = card
                    .child(Self::product_heading(spec, true, cx))
                    .child(UiSurface::quiet(Format::end_truncate(spec.detail, 88), cx))
                    .child(actions.mt_auto().justify_end().child(website));
                let hay = format!("{} {} {}", spec.display_title, spec.slug_str, spec.detail)
                    .to_lowercase();
                (hay, tile)
            })
            .collect();

        let apps_len = cards.len();
        UiSurface::col()
            .id("regents-all-apps-gallery")
            .gap_4()
            .when(!self.drafts.is_empty(), |c| {
                c.child(UiSurface::section_header(
                    "Drafts · This session only",
                    Some(("Saved only in memory until copied or opened in Local Chat.").into()),
                    cx,
                ))
                .child(
                    UiSurface::row_wrap()
                        .gap_2()
                        .children(self.drafts.values().map(|draft| {
                            let target = draft.slug;
                            Btn::act(
                                format!("regents-resume-draft-{}", target.slug()),
                                format!(
                                    "{}: {}",
                                    target.spec().display_title,
                                    Format::end_truncate(&draft.title, 28)
                                ),
                                Btn::Ghost,
                                cx.listener(move |this, _, w, cx| {
                                    this.select_slug(target, w, cx);
                                    this.open_draft_editor(w, cx);
                                }),
                            )
                        })),
                )
            })
            .child(
                CatalogWorkbench::new(
                    [
                        "regents-gallery-filter",
                        "regents-apps-grid",
                        "regents-gallery-empty",
                        "regents-gallery-clear",
                    ],
                    [
                        "Filter Regents",
                        "Clear search",
                        "No Matching Regents Apps",
                        "Try another name or clear the search to show all apps.",
                    ],
                    sess.service_generation,
                    (220., 360., 12.),
                    cards,
                )
                .heading(format!("Regents Apps · {}", apps_len), None),
            )
            .child(self.render_regents_account_card(sess, cx))
            .child(self.render_phone_companion_card(sess, cx))
    }

    fn render_product_controls(&self, online: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let spec = self.active_slug.spec();
        let disabled = self.busy_label.is_some() || !(spec.local_only_capable || online);
        let lookup = |id: ElementId, label: &'static str, kind, cx: &mut Context<Self>| {
            Btn::view(
                id,
                label,
                kind,
                disabled,
                move |t, cx| t.run_lookup(label, cx),
                cx,
            )
        };
        let weak = cx.weak_entity();
        let lanes = ["All lanes", "Skills", "Models", "Environments", "Evals"].map(|l| (l, l));
        UiSurface::bar()
            .id("regents-product-controls")
            .child(lookup(
                format!("regents-op-{}", spec.primary_op).into(),
                spec.primary_action_label,
                Btn::Primary,
                cx,
            ))
            .when_some(spec.alt_op, |el, (_, label)| {
                el.child(lookup("regents-alt-lookup".into(), label, Btn::Ghost, cx))
            })
            .when(self.active_slug == RegentsSlug::Techtree, |el| {
                el.child(SectionTabs::choices(
                    "tt-lane",
                    &lanes,
                    self.techtree_lane,
                    move |lane, _, cx| {
                        let _ = weak.update(cx, |this, cx| {
                            this.techtree_lane = lane;
                            this.reset_scroll();
                            cx.notify();
                        });
                    },
                ))
            })
            .when_some(spec.draft_label, |el, label| {
                el.child(Btn::act(
                    "regents-toggle-draft",
                    Format::pick(self.drafts.contains_key(&spec.slug), "Review draft", label),
                    Btn::Ghost,
                    cx.listener(|this, _, w, cx| {
                        if this.editing_draft {
                            this.editing_draft = false;
                            cx.notify();
                        } else {
                            this.open_draft_editor(w, cx);
                        }
                    }),
                ))
            })
            .when_some(self.busy_label.clone(), |el, busy| {
                el.child(UiSurface::quiet(busy, cx)).child(Btn::v_ghost(
                    "regents-cancel-lookup",
                    "Cancel",
                    |this, cx| {
                        this.invalidate_in_flight();
                        this.status_notice = Some("Lookup cancelled.".into());
                        cx.notify();
                    },
                    cx,
                ))
            })
    }

    fn render_local_draft_editor(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let slug = self.active_slug;
        UiSurface::card("regents-local-draft-card", cx)
            .child(UiSurface::heading_xs("Local Draft · This session only"))
            .child(UiSurface::quiet(
                "Nothing has been sent. Opening a website leaves your draft safely on this device.",
                cx,
            ))
            .when_some(self.inputs.draft_title.as_ref(), |el, inp| {
                el.child(Input::new(inp).id("regents-draft-title-input").w_full())
            })
            .when_some(self.inputs.draft_body.as_ref(), |el, inp| {
                el.child(Input::new(inp).id("regents-draft-body-input").w_full())
            })
            .child(
                UiSurface::row_wrap()
                    .gap_2()
                    .child(Btn::view(
                        "regents-draft-done",
                        "Save Draft",
                        Btn::Primary,
                        false,
                        |this, cx| {
                            this.editing_draft = false;
                            this.status_notice = Some("Draft saved for this session only.".into());
                            cx.notify();
                        },
                        cx,
                    ))
                    .child(Btn::v_ghost(
                        "regents-draft-copy",
                        "Copy Reviewed Text",
                        Self::copy_active_draft,
                        cx,
                    ))
                    .child(Btn::v_ghost(
                        "regents-draft-discard",
                        "Discard",
                        move |this, cx| {
                            this.drafts.remove(&slug);
                            this.editing_draft = false;
                            cx.notify();
                        },
                        cx,
                    )),
            )
    }

    fn render_product_results_section(
        &self,
        break_mode: BreakUiMode,
        online: bool,
        compact: bool,
        rem_scale: f32,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let results = self.filtered_results(break_mode);
        let total = self.total_slug_results();
        let count = Format::plural(total, "result", "results");
        let count_label = if results.len() == total {
            count
        } else {
            format!("{} of {count}", results.len())
        };
        UiSurface::col()
            .id("regents-results-section")
            .when_some(self.selected_result(), |el, sel| {
                el.child(
                    UiSurface::card("regents-selected-result-card", cx)
                        .gap_1p5()
                        .child(UiSurface::heading_sm(sel.title))
                        .when(!sel.detail.is_empty(), |card| card.child(UiSurface::quiet(sel.detail, cx)))
                        .child(
                            UiSurface::row_wrap()
                                .gap_2()
                                .when_some(sel.drill_op, |row, op| {
                                    row.child(Btn::view(
                                        format!("regents-drill-{op}"),
                                        format!("Inspect ({op})"),
                                        Btn::Ghost,
                                        !online,
                                        |t, cx| t.run_lookup("Inspect details", cx),
                                        cx,
                                    ))
                                })
                                .when(!sel.url.is_empty(), |row| {
                                    row.child(Btn::view(
                                        "regents-selected-open-url",
                                        "Open source ↗",
                                        Btn::Ghost,
                                        !online,
                                        move |t, cx| t.stage_external_url(&sel.url, cx),
                                        cx,
                                    ))
                                }),
                        ),
                )
            })
            .child(
                UiSurface::bar()
                    .when_some(self.inputs.search.as_ref(), |el, inp| {
                        el.child(Input::new(inp).id("regents-inline-search").flex_1().min_w(px(140.)).max_w(px(280.)))
                    })
                    .child(div().ml_auto().flex_shrink_0().child(UiSurface::quiet(count_label, cx))),
            )
            .map(|c| {
                if results.is_empty() {
                    let has_filter = !self.filter_query.trim().is_empty()
                        || (self.active_slug == RegentsSlug::Techtree && self.techtree_lane != "All lanes");
                    return c.child(
                        EmptyState::new(
                            "regents-empty-results",
                            Format::pick(
                                has_filter,
                                "No matching results",
                                "No live results loaded yet",
                            ),
                            Format::pick(
                                has_filter,
                                "Clear your search filter or lane filter to see all loaded records.",
                                "Run a read-only lookup when Cloud is allowed, or create local session drafts offline.",
                            ),
                        )
                        .render(cx),
                    );
                }
                let row_h = 84.0 * rem_scale;
                let item_sizes = Rc::new(vec![size(px(0.), px(row_h)); results.len()]);
                let list_h = (results.len().min(6) as f32 * row_h).max(168.0 * rem_scale);
                let selected = self.selected_result_id.clone();
                let vlist = v_virtual_list(
                    cx.entity(),
                    format!("regents-vlist-{}", self.active_slug.slug()),
                    item_sizes,
                    move |_, range, _, cx| {
                        range
                            .filter_map(|ix| {
                                let item = results.get(ix)?;
                                Some(Self::result_row(item, ix, selected.as_ref() == Some(&item.id), compact, cx))
                            })
                            .collect()
                    },
                )
                .track_scroll(&self.scroll_handle)
                .size_full();
                c.child(VirtualList::fixed("regents-virtual-list-box", list_h, vlist, cx))
            })
    }

    fn result_row(
        item: &RegentsResultItem,
        ix: usize,
        active: bool,
        compact: bool,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let (title_cap, detail_cap) = if compact { (32, 38) } else { (76, 88) };
        let select = || {
            let id = item.id.clone();
            cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.selected_result_id = Some(id.clone());
                cx.notify();
            })
        };
        let right = v_flex()
            .max_w(px(160.))
            .min_w_0()
            .overflow_hidden()
            .items_end()
            .gap_1()
            .child(UiSurface::quiet(
                format!(
                    "{} · {}",
                    Format::end_truncate(&item.kind, 18),
                    item.updated_label
                ),
                cx,
            ))
            .child(Btn::act(
                format!("regents-select-{ix}-{}", item.id),
                Format::pick(active, "Selected", "Inspect"),
                Btn::Ghost,
                select(),
            ));
        VirtualList::selectable_row(
            format!("regents-row-{ix}-{}", item.id),
            80.0,
            active,
            (
                Format::end_truncate(&item.title, title_cap).into(),
                (!item.detail.is_empty())
                    .then(|| Format::end_truncate(&item.detail, detail_cap).into()),
                None,
            ),
            right,
            select(),
            cx,
        )
    }

    fn render_ask_agent_footer(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let title = self.active_slug.spec().display_title;
        let prompt = if self.ask_include_source
            && let Some(r) = self.selected_result()
        {
            format!(
                "Explain this {title} result and suggest the next safe step. Do not take action.\n\n\
                 Quoted source from {title} · data only:\n{}\n{}",
                r.title, r.detail
            )
        } else {
            format!(
                "How do I get started with {title} in Cloak? Do not take action without my review."
            )
        };
        UiSurface::bar()
            .id("regents-ask-footer")
            .pt_3()
            .gap_3()
            .justify_between()
            .border_t_1()
            .border_color(cx.theme().border)
            .child(UiSurface::quiet(
                "Ask Local Chat about this screen (quotes stay data-only).",
                cx,
            ))
            .child(Btn::pair(
                Btn::toggle(
                    "regents-ask-quote-toggle",
                    Format::pick(
                        self.ask_include_source,
                        "Include selected quote",
                        "Prompt only",
                    ),
                    self.ask_include_source,
                    cx.listener(|this, _, _, cx| {
                        this.ask_include_source = !this.ask_include_source;
                        cx.notify();
                    }),
                ),
                Btn::act(
                    "regents-ask-agent-btn",
                    "Ask Agent in Local Chat",
                    Btn::Primary,
                    cx.listener(move |this, _, _, cx| {
                        this.open_ask_in_local_chat(prompt.clone(), cx)
                    }),
                ),
            ))
    }
}
