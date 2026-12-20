//! Main Regents sphere UI shell powered by `shared_integration` (`SearchableGallery`) & `cloak-ui-kit`.

use std::rc::Rc;

use cloak_ui_kit::{
    BreakUiMode, Btn, LucideIcon, NoticeTone, act_btn, banner, btn, btn_pair, card_box,
    choice_strip, col, compact_scroll_tabs, dev_preview_banner, empty_state_card, end_truncate,
    human_plural, notice_banner, pick, quiet_value, regents_crown_mark, regents_crown_tile,
    row_wrap, section_heading_sm, section_heading_xs, section_sub, selectable_mono,
    selectable_vlist_row, sidebar_rail, toggle_btn, v_btn, v_ghost, virtual_list_frame, wrap_bar,
};
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _, button::Button, h_flex, input::Input, v_flex,
    v_virtual_list,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::spheres::shared_integration::{
    REGENTS_ONLINE_BADGE, SearchableGallery, integration_posture_banner,
};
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
                    .when_else(compact, |el| el.p_2().gap_2(), |el| el.p_4().gap_3())
                    .overflow_y_scroll()
                    .when(compact, |c| c.child(self.render_compact_slug_bar(cx)))
                    .child(self.render_product_header(&sess, online, cx))
                    .when(break_mode != BreakUiMode::Normal, |el| {
                        el.child(dev_preview_banner(
                            break_mode,
                            "Showing synthetic preview results — switch to Live for real state.",
                            cx,
                        ))
                    })
                    .when(!online, |el| {
                        el.child(integration_posture_banner(
                            REGENTS_ONLINE_BADGE,
                            NoticeTone::SecurityOrange,
                            "Offline or Local only active — public Regents lookups are paused",
                            "Local SIWA identities, Defend records, drafts, and offline Phone \
                             Companion stay available.",
                            None,
                            cx,
                        ))
                    })
                    .children(
                        [
                            (NoticeTone::ErrorRed, &self.error_notice),
                            (NoticeTone::InfoBlue, &self.status_notice),
                        ]
                        .into_iter()
                        .filter_map(|(t, m)| {
                            m.as_ref().map(|msg| notice_banner(t, msg.clone(), None, cx))
                        }),
                    )
                    .when_some(self.staged_ask_prompt.clone(), |el, prompt| {
                        el.child(banner(
                            NoticeTone::Neutral,
                            "Staged Local Chat prompt (data-only quote; active Chat draft untouched)",
                            end_truncate(&prompt, 120),
                            cx,
                        ))
                    })
                    .when_some(self.pending_external_url.clone(), |el, url| {
                        el.child(self.render_external_browser_confirm(&url, &sess, online, cx))
                    })
                    .when(self.agents_modal_open, |el| el.child(self.render_agents_modal(&sess, cx)))
                    .map(|pane| {
                        let pane = match self.active_slug {
                            RegentsSlug::Gallery => {
                                return pane.child(self.render_all_apps_gallery(&sess, online, cx));
                            }
                            RegentsSlug::Mobile => pane.child(self.render_phone_companion_card(&sess, cx)),
                            _ => pane
                                .child(self.render_product_controls(online, cx))
                                .when(self.editing_draft, |p| p.child(self.render_local_draft_editor(cx))),
                        };
                        pane.child(self.render_product_results_section(break_mode, online, compact, rem_scale, cx))
                            .when(self.active_slug == RegentsSlug::Techtree, |p| {
                                p.child(self.render_regents_account_card(&sess, cx))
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
        let items = REGENTS_PRODUCTS.map(|s| (s.slug, s.display_title));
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
                let button = Button::new(format!("regents-slug-{}", spec.slug_str))
                    .xsmall()
                    .w_full()
                    .justify_start()
                    .on_click(cx.listener(move |this, _, w, cx| this.select_slug(target, w, cx)))
                    .child(
                        h_flex()
                            .w_full()
                            .min_w_0()
                            .gap_2()
                            .child(regents_crown_mark(16.0, rgb(spec.accent_hex).into()))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_xs()
                                    .font_medium()
                                    .child(spec.display_title),
                            ),
                    );
                v_flex()
                    .w_full()
                    .gap_0p5()
                    .when_some(spec.sidebar_group, |col, group| {
                        col.child(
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

    fn product_heading(spec: &RegentsProductSpec, in_gallery: bool, cx: &App) -> Div {
        let (size, title, subtitle) = if in_gallery {
            (
                30.0,
                section_heading_sm(spec.display_title),
                pick(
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
            .child(regents_crown_tile(spec.accent_hex, size))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .when(!in_gallery, |c| c.gap_0p5())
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
                    cx.listener(|this, _, w, cx| {
                        if this.agents_modal_open {
                            this.close_agents_modal(w, cx);
                        } else {
                            this.agents_modal_open = true;
                        }
                        cx.notify();
                    }),
                ),
                v_btn(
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
        let confirm = v_btn(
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
        let cancel = v_ghost(
            "regents-ext-cancel",
            "Cancel",
            |this, cx| {
                this.pending_external_url = None;
                cx.notify();
            },
            cx,
        );
        banner(
            NoticeTone::InfoBlue,
            pick(
                approved,
                "Open this link in your browser?",
                "This link isn’t an approved Regents destination.",
            ),
            "Verify the destination URL before opening your system browser.",
            cx,
        )
        .id("regents-external-url-confirm")
        .child(selectable_mono(
            "regents-external-url-text",
            url.to_owned(),
            cx,
        ))
        .child(row_wrap().child(confirm).child(cancel))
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
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.stage_external_url(web_url, cx);
                }));
                let tile = card
                    .child(Self::product_heading(spec, true, cx))
                    .child(quiet_value(end_truncate(spec.detail, 88), cx))
                    .child(actions.mt_auto().justify_end().child(website));
                let hay = format!("{} {} {}", spec.display_title, spec.slug_str, spec.detail)
                    .to_lowercase();
                (hay, tile)
            })
            .collect();

        let apps_len = cards.len();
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
                    row_wrap()
                        .gap_2()
                        .children(self.drafts.values().map(|draft| {
                            let target = draft.slug;
                            act_btn(
                                format!("regents-resume-draft-{}", target.slug()),
                                format!(
                                    "{}: {}",
                                    target.spec().display_title,
                                    end_truncate(&draft.title, 28)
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
                SearchableGallery::new(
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
            v_btn(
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
        wrap_bar()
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
                el.child(quiet_value(busy, cx)).child(v_ghost(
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
        card_box("regents-local-draft-card", cx)
            .child(section_heading_xs("Local Draft · This session only"))
            .child(quiet_value(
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
                row_wrap()
                    .gap_2()
                    .child(v_btn(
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
                    .child(v_ghost(
                        "regents-draft-copy",
                        "Copy Reviewed Text",
                        Self::copy_active_draft,
                        cx,
                    ))
                    .child(v_ghost(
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
                        .when(!sel.detail.is_empty(), |card| card.child(quiet_value(sel.detail, cx)))
                        .child(
                            row_wrap()
                                .gap_2()
                                .when_some(sel.drill_op, |row, op| {
                                    row.child(v_btn(
                                        format!("regents-drill-{op}"),
                                        format!("Inspect ({op})"),
                                        Btn::Ghost,
                                        !online,
                                        |t, cx| t.run_lookup("Inspect details", cx),
                                        cx,
                                    ))
                                })
                                .when(!sel.url.is_empty(), |row| {
                                    row.child(v_btn(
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
                wrap_bar()
                    .when_some(self.inputs.search.as_ref(), |el, inp| {
                        el.child(Input::new(inp).id("regents-inline-search").flex_1().min_w(px(140.)).max_w(px(280.)))
                    })
                    .child(div().ml_auto().flex_shrink_0().child(quiet_value(count_label, cx))),
            )
            .map(|c| {
                if results.is_empty() {
                    let has_filter = !self.filter_query.trim().is_empty()
                        || (self.active_slug == RegentsSlug::Techtree && self.techtree_lane != "All lanes");
                    return c.child(empty_state_card(
                        "regents-empty-results",
                        pick(has_filter, "No matching results", "No live results loaded yet"),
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
                                Some(Self::result_row(item, ix, selected.as_ref() == Some(&item.id), compact, cx))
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
        let right = v_flex()
            .max_w(px(160.))
            .min_w_0()
            .overflow_hidden()
            .items_end()
            .gap_1()
            .child(quiet_value(
                format!("{} · {}", end_truncate(&item.kind, 18), item.updated_label),
                cx,
            ))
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
