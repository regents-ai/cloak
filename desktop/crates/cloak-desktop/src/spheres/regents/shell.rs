//! Main Regents sphere UI shell:
//! - Product rail and gallery share the same thirteen-block marks.
//! - `All Apps` gallery grid, editable session-only drafts, native `v_virtual_list`,
//!   `cloak_core::regents_work::valid_url` external link validation bar, and Ask Agent footer.

use super::schema::{
    REGENTS_PRODUCTS, RegentsProductSpec, RegentsResultItem, RegentsSlug, regents_online_allowed,
};
use super::state::RegentsWorkbenchView;
use crate::state::{AppSession, gallery};
use crate::workspace::LayoutTier;
use cloak_ui_kit::{
    BreakUiMode, Btn, LucideIcon, NoticeTone, act_btn, banner, btn, btn_pair, card_box,
    choice_strip, col, compact_scroll_tabs, dev_preview_banner, empty_state_card, end_truncate,
    human_plural, middle_truncate, notice_banner, pick, quiet_value, regents_crown_mark,
    regents_crown_tile, regents_product_mark, row_wrap, section_heading_sm, section_heading_xs,
    section_sub, selectable_vlist_row, sidebar_rail, toggle_btn, v_ghost, virtual_list_frame,
    wrap_bar,
};
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _, button::Button, h_flex, input::Input, v_flex,
    v_virtual_list,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::rc::Rc;

impl Render for RegentsWorkbenchView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let sess = self.session.read(cx).clone();
        self.sync_session_posture(&sess, cx);
        self.ensure_mounted(window, cx);
        let break_mode = self.break_ui_mode(cx);
        let online = regents_online_allowed(sess.security_profile, sess.offline_session_enforced);
        let browser_available = online && break_mode == BreakUiMode::Normal;
        let vp = window.viewport_size();
        let compact = LayoutTier::from_viewport(vp.width, window.rem_size()).is_narrow();
        let rem_scale = (f32::from(window.rem_size()) / 16.0).max(1.0);

        h_flex()
            .id("regents-workbench-shell")
            .size_full()
            .min_w_0()
            .overflow_hidden()
            .when(!compact, |row| row.child(self.render_product_rail(cx)))
            .child(
                v_flex()
                    .id("regents-main-pane")
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .when(compact, |el| el.p_2().gap_2())
                    .when(!compact, |el| el.p_4().gap_3())
                    .overflow_y_scroll()
                    .when(compact, |c| c.child(self.render_compact_slug_bar(cx)))
                    .child(self.render_product_header(&sess, browser_available, cx))
                    .when(break_mode != BreakUiMode::Normal, |el| {
                        el.child(dev_preview_banner(
                            break_mode,
                            "Showing synthetic preview results — switch to Live for real workspace state.",
                            cx,
                        ))
                    })
                    .when(!online, |el| {
                        el.child(banner(
                            NoticeTone::SecurityOrange,
                            "Offline or Local only active — public Regents lookups and web links are paused",
                            "Local SIWA identities, Defend repair records and session drafts stay available.",
                            cx,
                        ))
                    })
                    .when_some(self.error_notice.clone(), |el, err| {
                        el.child(notice_banner(NoticeTone::ErrorRed, err, None, cx))
                    })
                    .when_some(self.status_notice.clone(), |el, note| {
                        el.child(notice_banner(NoticeTone::InfoBlue, note, None, cx))
                    })
                    .when_some(self.staged_ask_prompt.clone(), |el, prompt| {
                        el.child(banner(
                            NoticeTone::Neutral,
                            "Staged Local Chat prompt (data-only quote; active Chat draft untouched)",
                            end_truncate(&prompt, 120),
                            cx,
                        ))
                    })
                    .when_some(self.pending_external_url.clone(), |el, url| {
                        el.child(self.render_external_browser_confirm(&url, &sess, browser_available, cx))
                    })
                    .when(self.agents_modal_open, |el| {
                        el.child(self.render_agents_modal(&sess, cx))
                    })
                    .map(|pane| {
                        let pane = match self.active_slug {
                            RegentsSlug::Gallery => {
                                return pane.child(self.render_all_apps_gallery(window, &sess, browser_available, cx));
                            }
                            RegentsSlug::Mobile => {
                                pane.child(self.render_mobile_content(&sess, cx))
                            }
                            _ => pane
                                .child(self.render_product_controls(online, cx))
                                .when(self.editing_draft, |pane| {
                                    pane.child(self.render_local_draft_editor(cx))
                                }),
                        };
                        pane.child(self.render_product_results_section(
                            break_mode, online, compact, rem_scale, cx,
                        ))
                            .when(self.active_slug == RegentsSlug::Techtree, |pane| {
                                pane.child(self.render_regents_account_card(&sess, cx))
                            })
                    })
                    .when(self.active_slug != RegentsSlug::Siwa, |el| {
                        el.child(self.render_ask_agent_footer(cx))
                    }),
            )
    }
}

impl RegentsWorkbenchView {
    fn render_compact_slug_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let items = REGENTS_PRODUCTS.map(|spec| (spec.slug, spec.display_title));
        let weak = cx.weak_entity();
        compact_scroll_tabs(
            "regents-compact-slugs",
            "regents-cslug",
            &items,
            self.active_slug,
            move |slug, w, cx| {
                let _ = weak.update(cx, |this, cx| this.select_slug(slug, w, cx));
            },
        )
        .map(cloak_ui_kit::horizontal_scroll)
    }

    fn render_product_rail(&self, cx: &mut Context<Self>) -> impl IntoElement {
        sidebar_rail("regents-product-rail", 192.0, cx)
            .p_2p5()
            .child(
                h_flex()
                    .px_2()
                    .py_1p5()
                    .gap_2()
                    .child(regents_crown_tile(0x0A84FF, 22.0))
                    .child(section_heading_sm("Regents")),
            )
            .children(REGENTS_PRODUCTS.iter().map(|spec| {
                let target = spec.slug;
                let title = div()
                    .flex_1()
                    .min_w_0()
                    .text_xs()
                    .font_medium()
                    .child(spec.display_title);
                let button =
                    Button::new(format!("regents-slug-{}", spec.slug_str))
                        .xsmall()
                        .w_full()
                        .justify_start()
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.select_slug(target, window, cx)
                        }))
                        .child(
                            h_flex()
                                .w_full()
                                .min_w_0()
                                .gap_2()
                                .child(Self::product_mark(spec, 16.))
                                .child(title),
                        );
                v_flex()
                    .w_full()
                    .gap_0p5()
                    .when_some(spec.sidebar_group, |column, group| {
                        column.child(
                            section_heading_xs(group)
                                .px_2()
                                .pt_2()
                                .pb_0p5()
                                .text_color(cx.theme().muted_foreground),
                        )
                    })
                    .child(cloak_ui_kit::sidebar_button(
                        button,
                        self.active_slug == target,
                        cx,
                    ))
            }))
    }

    fn product_mark(spec: &RegentsProductSpec, size: f32) -> Div {
        let color = rgb(spec.accent_hex).into();
        let cells = match spec.slug {
            RegentsSlug::Gallery | RegentsSlug::Protocol => {
                return h_flex().h(px(size)).child(regents_crown_mark(size, color));
            }
            RegentsSlug::Techtree => [2, 6, 7, 8, 10, 11, 12, 13, 14, 17, 21, 22, 23], // Pine
            RegentsSlug::Keyfleet => [0, 1, 2, 5, 7, 10, 11, 12, 13, 14, 17, 19, 24],  // Key
            RegentsSlug::Patchbay => [1, 3, 6, 8, 10, 11, 12, 13, 14, 16, 17, 18, 22], // Plug
            RegentsSlug::Autolaunch => [4, 7, 9, 12, 14, 15, 17, 19, 20, 21, 22, 23, 24], // Market
            RegentsSlug::Chainagent => [2, 3, 4, 7, 9, 11, 12, 13, 15, 17, 20, 21, 22], // Links
            RegentsSlug::Siwa => [1, 2, 3, 6, 8, 10, 11, 12, 13, 14, 15, 17, 19],      // Passkey
            RegentsSlug::Defend => [0, 2, 4, 5, 6, 7, 8, 9, 11, 13, 17, 21, 23],       // Keep
            RegentsSlug::Mobile => [1, 2, 3, 6, 8, 11, 13, 16, 17, 18, 21, 22, 23],    // Handset
        };
        regents_product_mark(cells, size, color)
    }

    fn product_heading(spec: &RegentsProductSpec, in_gallery: bool, cx: &App) -> Div {
        let (mark, title, subtitle) = if in_gallery {
            (
                Self::product_mark(spec, 51.),
                section_heading_sm(spec.display_title),
                pick(
                    spec.local_only_capable,
                    "Available offline",
                    "Public lookup",
                ),
            )
        } else {
            (
                Self::product_mark(spec, 34.),
                div().text_lg().font_semibold().child(spec.display_title),
                spec.detail,
            )
        };
        h_flex()
            .min_w_0()
            .gap_2p5()
            .when_else(
                in_gallery,
                |row| row.w_full(),
                |row| row.flex_1().min_w(px(224.)).max_w_full(),
            )
            .child(mark)
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .when(!in_gallery, |col| col.gap_0p5())
                    .child(title)
                    .child(quiet_value(subtitle, cx)),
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
        wrap_bar()
            .id("regents-product-header")
            .gap_3()
            .items_start()
            .justify_between()
            .child(Self::product_heading(spec, false, cx))
            .child(btn_pair(
                btn(
                    "regents-open-agents-modal",
                    "Regents Agents…",
                    Btn::Primary,
                    sess.locked && !self.agents_modal_open,
                    cx.listener(|this, _, window, cx| {
                        if this.agents_modal_open {
                            this.close_agents_modal(window, cx);
                        } else {
                            this.agents_modal_open = true;
                        }
                        cx.notify();
                    }),
                ),
                btn(
                    "regents-open-web",
                    format!("Open {} ↗", spec.display_title),
                    Btn::Ghost,
                    !online || sess.locked,
                    cx.listener(move |this, _, _, cx| this.stage_external_url(spec.web_url, cx)),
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
        wrap_bar()
            .id("regents-external-url-confirm")
            .px_3()
            .py_2()
            .gap_3()
            .justify_between()
            .rounded(px(10.))
            .bg(cx.theme().secondary)
            .border_1()
            .border_color(rgb(
                NoticeTone::SecurityOrange.border_hex(cx.theme().is_dark())
            ))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_0p5()
                    .child(section_heading_xs(pick(
                        approved,
                        "Open this link in your browser?",
                        "This link isn’t an approved Regents destination.",
                    )))
                    .child(quiet_value(middle_truncate(url, 64), cx)),
            )
            .child(btn_pair(
                act_btn(
                    "regents-ext-cancel",
                    "Cancel",
                    Btn::Ghost,
                    cx.listener(|this, _, _, cx| {
                        this.pending_external_url = None;
                        cx.notify();
                    }),
                ),
                btn(
                    "regents-ext-confirm",
                    "Open in Browser",
                    Btn::Primary,
                    !approved || !online || sess.locked,
                    cx.listener(move |this, _, _, cx| {
                        if this.pending_external_url.as_ref() != Some(&url_owned) {
                            return;
                        }
                        this.pending_external_url = None;
                        if approved && super::browser_session_allowed(&this.service) {
                            cx.open_url(&url_owned);
                            this.error_notice = None;
                        } else {
                            this.error_notice =
                                Some("This link is unavailable in this session.".into());
                        }
                        cx.notify();
                    }),
                ),
            ))
    }

    fn render_all_apps_gallery(
        &self,
        window: &mut Window,
        sess: &AppSession,
        online: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let pins = self
            .workspace
            .read_with(cx, |ws, cx| ws.command_wheel_state(cx).pinned_sphere_apps)
            .unwrap_or_default();
        let (filter, search) = cloak_ui_kit::gallery_search(
            "regents-gallery-filter",
            "Filter Regents",
            sess.service_generation,
            window,
            cx,
        );
        let query = filter.read(cx).value().trim().to_lowercase();
        let mut apps: Vec<_> = REGENTS_PRODUCTS
            .iter()
            .filter(|p| p.slug != RegentsSlug::Gallery)
            .filter(|p| {
                query.is_empty()
                    || [p.display_title, p.slug_str, p.detail]
                        .iter()
                        .any(|s| s.to_lowercase().contains(&query))
            })
            .map(|p| (p, format!("regents.{}", p.slug_str)))
            .collect();
        apps.sort_by_key(|(_, key)| !pins.contains(key));
        col()
            .id("regents-all-apps-gallery")
            .gap_4()
            .when(!self.drafts.is_empty(), |c| {
                c.child(section_sub(
                    "Drafts · This session only",
                    "Saved only in memory until copied or opened in Local Chat.",
                    cx,
                ))
                .child(
                    h_flex()
                        .w_full()
                        .gap_2()
                        .flex_wrap()
                        .children(self.drafts.values().map(|draft| {
                            let target = draft.slug;
                            let title = end_truncate(&draft.title, 28);
                            act_btn(
                                format!("regents-resume-draft-{}", target.slug()),
                                format!("{}: {title}", target.spec().display_title),
                                Btn::Ghost,
                                cx.listener(move |this, _, window, cx| {
                                    this.select_slug(target, window, cx);
                                    this.open_draft_editor(window, cx);
                                }),
                            )
                        })),
                )
            })
            .child(
                wrap_bar()
                    .justify_between()
                    .child(section_heading_sm(format!("Regents Apps · {}", apps.len())))
                    .child(search),
            )
            .when(apps.is_empty(), |c| {
                let clear = act_btn(
                    "regents-gallery-clear",
                    "Clear search",
                    Btn::Ghost,
                    move |_, w, cx| {
                        filter.update(cx, |s, cx| s.set_value("", w, cx));
                    },
                );
                c.child(empty_state_card(
                    "regents-gallery-empty",
                    "No Matching Regents Apps",
                    "Try another name or clear the search to show all apps.",
                    Some(clear.into_any_element()),
                    cx,
                ))
            })
            .when(!apps.is_empty(), |c| {
                c.child(cloak_ui_kit::GalleryGrid {
                    id: "regents-apps-grid",
                    min: 220.,
                    max: 360.,
                    gap: 12.,
                    cards: apps
                        .into_iter()
                        .map(|(spec, key)| {
                            let target = spec.slug;
                            let (card, actions) = gallery::card(
                                card_box(format!("regents-card-box-{}", spec.slug_str), cx),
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
                            .on_click(cx.listener(
                                move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.stage_external_url(web_url, cx);
                                },
                            ));
                            card.child(Self::product_heading(spec, true, cx))
                                .child(quiet_value(end_truncate(spec.detail, 88), cx))
                                .child(actions.mt_auto().justify_end().child(website))
                        })
                        .collect(),
                })
            })
            .child(self.render_regents_account_card(sess, cx))
            .child(self.render_mobile_content(sess, cx))
    }

    fn render_product_controls(&self, online: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let spec = self.active_slug.spec();
        let can_run = spec.local_only_capable || online;
        let disabled = self.busy_label.is_some() || !can_run;
        let lookup = |id: ElementId, label: &'static str, kind| {
            btn(
                id,
                label,
                kind,
                disabled,
                cx.listener(move |this, _, _, cx| this.run_lookup(label, cx)),
            )
        };
        let weak = cx.weak_entity();
        let lanes =
            ["All lanes", "Skills", "Models", "Environments", "Evals"].map(|lane| (lane, lane));
        wrap_bar()
            .id("regents-product-controls")
            .child(lookup(
                format!("regents-op-{}", spec.primary_op).into(),
                spec.primary_action_label,
                Btn::Primary,
            ))
            .when_some(spec.alt_op, |el, (_, label)| {
                el.child(lookup("regents-alt-lookup".into(), label, Btn::Ghost))
            })
            .when(self.active_slug == RegentsSlug::Techtree, |el| {
                el.child(choice_strip(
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
                el.child(act_btn(
                    "regents-toggle-draft",
                    pick(self.drafts.contains_key(&spec.slug), "Review draft", label),
                    Btn::Ghost,
                    cx.listener(|this, _, window, cx| {
                        if this.editing_draft {
                            this.editing_draft = false;
                            cx.notify();
                        } else {
                            this.open_draft_editor(window, cx);
                        }
                    }),
                ))
            })
            .when_some(self.busy_label.clone(), |el, busy| {
                el.child(quiet_value(busy, cx)).child(act_btn(
                    "regents-cancel-lookup",
                    "Cancel",
                    Btn::Ghost,
                    cx.listener(|this, _, _, cx| {
                        this.invalidate_in_flight();
                        this.status_notice = Some("Lookup cancelled.".into());
                        cx.notify();
                    }),
                ))
            })
    }

    fn render_local_draft_editor(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let slug = self.active_slug;
        card_box("regents-local-draft-card", cx)
            .child(section_heading_xs("Local Draft · This session only"))
            .child(quiet_value(
                "Nothing has been sent. Opening a website leaves your draft safely on this device.",
                cx,
            ))
            .when_some(self.draft_title_input.as_ref(), |el, inp| {
                el.child(Input::new(inp).id("regents-draft-title-input").w_full())
            })
            .when_some(self.draft_body_input.as_ref(), |el, inp| {
                el.child(Input::new(inp).id("regents-draft-body-input").w_full())
            })
            .child(
                row_wrap()
                    .gap_2()
                    .child(act_btn(
                        "regents-draft-done",
                        "Save Draft",
                        Btn::Primary,
                        cx.listener(|this, _, _, cx| {
                            this.editing_draft = false;
                            this.status_notice = Some("Draft saved for this session only.".into());
                            cx.notify();
                        }),
                    ))
                    .child(v_ghost(
                        "regents-draft-copy",
                        "Copy Reviewed Text",
                        Self::copy_active_draft,
                        cx,
                    ))
                    .child(act_btn(
                        "regents-draft-discard",
                        "Discard",
                        Btn::Ghost,
                        cx.listener(move |this, _, _, cx| {
                            this.drafts.remove(&slug);
                            this.editing_draft = false;
                            cx.notify();
                        }),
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
        let count = human_plural(total, "result", "results");
        let count_label = if results.len() == total {
            count
        } else {
            format!("{} of {count}", results.len())
        };
        col()
            .id("regents-results-section")
            .when_some(self.selected_result(), |el, sel| {
                el.child(
                    card_box("regents-selected-result-card", cx)
                        .gap_1p5()
                        .child(section_heading_sm(sel.title))
                        .when(!sel.detail.is_empty(), |card| {
                            card.child(quiet_value(sel.detail, cx))
                        })
                        .child(
                            row_wrap()
                                .gap_2()
                                .when_some(sel.drill_op, |row, op| {
                                    row.child(btn(
                                        format!("regents-drill-{op}"),
                                        format!("Inspect ({op})"),
                                        Btn::Ghost,
                                        !online || (self.active_slug == RegentsSlug::Mobile
                                            && break_mode != BreakUiMode::Normal),
                                        cx.listener(|this, _, _, cx| {
                                            this.run_lookup("Inspect details", cx)
                                        }),
                                    ))
                                })
                                .when(!sel.url.is_empty(), |row| {
                                    row.child(btn(
                                        "regents-selected-open-url",
                                        "Open source ↗",
                                        Btn::Ghost,
                                        !online || break_mode != BreakUiMode::Normal,
                                        cx.listener(move |this, _, _, cx| {
                                            this.stage_external_url(&sel.url, cx);
                                        }),
                                    ))
                                }),
                        ),
                )
            })
            .child(
                wrap_bar()
                    .when_some(self.search_input.as_ref(), |el, inp| {
                        el.child(
                            Input::new(inp)
                                .id("regents-inline-search")
                                .flex_1()
                                .min_w(px(140.))
                                .max_w(px(280.)),
                        )
                    })
                    .child(
                        div()
                            .ml_auto()
                            .flex_shrink_0()
                            .child(quiet_value(count_label, cx)),
                    ),
            )
            .map(|c| {
                if results.is_empty() {
                    let has_filter = !self.filter_query.trim().is_empty()
                        || (self.active_slug == RegentsSlug::Techtree
                            && self.techtree_lane != "All lanes");
                    return c.child(empty_state_card(
                        "regents-empty-results",
                        pick(
                            has_filter,
                            "No matching results",
                            "No live results loaded yet",
                        ),
                        pick(
                            has_filter,
                            "Clear your search filter or lane filter to see all loaded records.",
                            "Run a read-only lookup when Cloud is allowed, or create local session drafts offline.",
                        ),
                        None,
                        cx,
                    ));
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
                                let active = selected.as_ref() == Some(&item.id);
                                Some(Self::result_row(item, ix, active, compact, cx))
                            })
                            .collect()
                    },
                )
                .track_scroll(&self.scroll_handle)
                .size_full();
                c.child(virtual_list_frame("regents-virtual-list-box", list_h, vlist, cx))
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
        let kind = end_truncate(&item.kind, 18);
        let right = v_flex()
            .max_w(px(160.))
            .min_w_0()
            .overflow_hidden()
            .items_end()
            .gap_1()
            .child(quiet_value(format!("{kind} · {}", item.updated_label), cx))
            .child(act_btn(
                format!("regents-select-{ix}-{}", item.id),
                pick(active, "Selected", "Inspect"),
                Btn::Ghost,
                select(),
            ));
        selectable_vlist_row(
            format!("regents-row-{ix}-{}", item.id),
            80.0,
            active,
            (
                end_truncate(&item.title, title_cap).into(),
                (!item.detail.is_empty()).then(|| end_truncate(&item.detail, detail_cap).into()),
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
        wrap_bar()
            .id("regents-ask-footer")
            .pt_3()
            .gap_3()
            .justify_between()
            .border_t_1()
            .border_color(cx.theme().border)
            .child(quiet_value(
                "Ask Local Chat about this screen (quotes stay data-only).",
                cx,
            ))
            .child(btn_pair(
                toggle_btn(
                    "regents-ask-quote-toggle",
                    pick(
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
                act_btn(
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
