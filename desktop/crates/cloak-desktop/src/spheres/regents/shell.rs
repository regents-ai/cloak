//! Main Regents sphere UI shell powered by `cloak-ui-kit` (`LedgerWorkbench`, `CatalogWorkbench`,
//! `VirtualList::uniform_or_empty`, `ConfirmSheet::external_url`, `ActionBar`, `SidebarShell`).

use cloak_core::predict::desk::Mode;
use cloak_ui_kit::{
    ActionBar, BrandMark, BreakUiHarness, BreakUiMode, Btn, CatalogWorkbench, ConfirmSheet,
    EmptyState, Format, LedgerWorkbench, LucideIcon, NavRow, NoticeTone, PageHeader, PostureBanner,
    SearchInput, SectionTabs, SidebarShell, UiSurface, VirtualList,
};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, h_flex, input::Input, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::shared_shell::LayoutTier;
use crate::spheres::shared_integration::integration_posture_banner;
use crate::state::{AppSession, gallery};

use super::schema::{
    REGENTS_PRODUCTS, RegentsProductSpec, RegentsResultItem, RegentsSlug, regents_online_allowed,
};
use super::state::RegentsWorkbenchView;

fn product_card(slug: RegentsSlug) -> Option<cloak_ui_kit::IntegrationCard> {
    cloak_ui_kit::IntegrationCard::find(match slug {
        RegentsSlug::Protocol => "regents",
        _ => slug.slug(),
    })
}

impl Render for RegentsWorkbenchView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let sess = self.session.read(cx).clone();
        self.sync_session_posture(&sess, cx);
        self.ensure_mounted(window, cx);
        let (mode, online) = (
            self.break_ui_mode(cx),
            regents_online_allowed(sess.security_profile, sess.offline_session_enforced),
        );
        let compact =
            LayoutTier::from_viewport(window.viewport_size().width, window.rem_size()).is_narrow();
        let rem_scale = (f32::from(window.rem_size()) / 16.0).max(1.0);
        let notices = self.build_notices(&sess, mode, online, cx);
        let mut wb = LedgerWorkbench::new("regents-workbench-shell", "regents-main-pane", compact)
            .sidebar(self.render_product_rail(cx))
            .compact_bar(self.render_compact_slug_bar(window, cx))
            .header(self.render_product_header(&sess, online, cx))
            .notices(notices);
        if self.st.active_slug == RegentsSlug::Gallery {
            wb = wb.toolbar(self.prediction_tabs(window, cx, |id, name, active, app| {
                self.shell.tab_marker(id, name, "pages", active, app)
            }));
        } else if self.st.active_slug == RegentsSlug::Chainagent {
            wb = wb.toolbar(UiSurface::bar().child(Btn::ghost(
                "chainagent-watches",
                "Manage watches",
                cx.listener(|t, _, _, cx| t.open_desk("chainagent", "watches", cx)),
            )));
        }
        wb = match self.st.active_slug {
            RegentsSlug::Gallery => wb.child(self.render_all_apps_gallery(&sess, online, cx)),
            RegentsSlug::Mobile if mode == BreakUiMode::Normal => {
                wb.child(self.render_phone_companion_card(&sess, cx))
            }
            RegentsSlug::Mobile => wb
                .child(self.render_phone_companion_card(&sess, cx))
                .child(self.render_product_results_section(mode, online, compact, rem_scale, cx)),
            _ => {
                let mut w = wb.child(self.render_product_controls(online, sess.locked, cx));
                if self.st.draft_editor_slug == Some(self.st.active_slug) {
                    w = w.child(self.render_local_draft_editor(cx));
                }
                // Patchbay's text is a remote query. An edited or blank query has no result set.
                let searching = self.st.active_slug == RegentsSlug::Patchbay
                    && mode == BreakUiMode::Normal
                    && online
                    && (self.st.filter_query.trim().is_empty()
                        || !self.results_by_slug.contains_key(&RegentsSlug::Patchbay));
                if !searching {
                    w = w.child(
                        self.render_product_results_section(mode, online, compact, rem_scale, cx),
                    );
                }
                if self.st.active_slug == RegentsSlug::Techtree {
                    w = w.child(self.render_regents_account_card(&sess, cx));
                }
                w
            }
        };
        if self.st.active_slug != RegentsSlug::Siwa {
            wb = wb.footer(self.render_ask_agent_footer(&sess, mode, cx));
        }
        wb.render()
    }
}

impl RegentsWorkbenchView {
    fn build_notices(
        &self,
        sess: &AppSession,
        mode: BreakUiMode,
        online: bool,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let mut out = Vec::new();
        if mode != BreakUiMode::Normal {
            let msg = "Showing synthetic preview results — switch to Live for real state.";
            out.push(BreakUiHarness::preview_banner(mode, msg, cx).into_any_element());
        }
        if !online {
            let det = "Identity checks, repair records and local drafts are still available.";
            out.push(
                integration_posture_banner(
                    (
                        if sess.offline_session_enforced {
                            "Offline Session"
                        } else if sess.security_profile
                            == cloak_core::security_profile::SecurityProfile::LocalOnly
                        {
                            "Local only"
                        } else {
                            "Anon only"
                        },
                        cloak_ui_kit::PrivacyBadgeTone::Neutral,
                    ),
                    NoticeTone::Neutral,
                    "Public Regents lookups are paused",
                    det,
                    None,
                    cx,
                )
                .into_any_element(),
            );
        }
        out.extend(PostureBanner::stack(
            None,
            self.st.error_notice.clone().map(Into::into),
            self.st.status_notice.clone().map(Into::into),
            cx,
        ));
        if let Some(url) = self.st.pending_external_url.clone() {
            out.push(
                self.render_external_browser_confirm(&url, sess, online, cx)
                    .into_any_element(),
            );
        }
        if self.st.agents_modal_open {
            out.push(self.render_agents_modal(sess, cx).into_any_element());
        }
        out
    }

    fn render_compact_slug_bar(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let items = REGENTS_PRODUCTS.iter().enumerate().map(|(ix, s)| {
            (
                s.slug,
                format!("regents-cslug-{ix}"),
                s.display_title.into(),
                None,
            )
        });
        div()
            .id("regents-compact-slugs")
            .child(SectionTabs::segmented(
                items,
                Some(self.st.active_slug),
                window.viewport_size().width - px(80.),
                window,
                cx,
                |id, name, active| self.shell.tab_marker(id, name, "tabs", active, cx),
                cx.listener(|t, slug: &RegentsSlug, w, cx| t.select_slug(*slug, w, cx)),
            ))
    }

    fn open_desk(&mut self, product: &str, item: &str, cx: &mut Context<Self>) {
        let prev = self.current_nav_destination();
        self.apply_sub_route(Some(product), Some(item));
        self.shell
            .record_sub_navigation(prev, self.current_nav_destination(), cx);
        cx.notify();
    }

    pub(super) fn prediction_tabs(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
        marker: impl Fn(&str, &str, bool, &App) -> Option<AnyElement>,
    ) -> Div {
        if self.st.prediction == Some(Mode::Chainagent) {
            return UiSurface::bar()
                .child(Btn::ghost(
                    "chainagent-back",
                    "← Chainagent",
                    cx.listener(|t, _, w, cx| t.select_slug(RegentsSlug::Chainagent, w, cx)),
                ))
                .child(UiSurface::heading_xs("Watches"));
        }
        let tabs = [
            ("coinbase", "regents-predict-coinbase", "Coinbase Markets"),
            ("cloak", "regents-predict-cloak", "Cloak {Predict}"),
        ];
        if let Some(mode) = self.st.prediction {
            let selected = Some(if mode == Mode::Coinbase {
                "coinbase"
            } else {
                "cloak"
            });
            let width = window.viewport_size().width - px(226.);
            return UiSurface::bar()
                .child(Btn::ghost(
                    "regents-predict-all-apps",
                    "← All Apps",
                    cx.listener(|t, _, w, cx| t.select_slug(RegentsSlug::Gallery, w, cx)),
                ))
                .child(SectionTabs::underline(
                    tabs.map(|(slug, id, label)| (slug, id, label.into(), None)),
                    selected,
                    width,
                    window,
                    cx,
                    |id, name, active| marker(id, name, active, cx),
                    cx.listener(|t, id: &&str, _, cx| t.open_desk("predict", id, cx)),
                ));
        }
        let links = UiSurface::row_wrap()
            .gap_1p5()
            .children(tabs.into_iter().map(|(slug, id, label)| {
                Btn::of(
                    id,
                    label,
                    Btn::Secondary,
                    false,
                    cx.listener(move |t, _, _, cx| t.open_desk("predict", slug, cx)),
                )
                .accessibility_label(format!("Open {label} predictions"))
            }));
        UiSurface::col()
            .gap_1p5()
            .child(UiSurface::section_header(
                "Predictions",
                Some("Open a separate prediction workspace.".into()),
                cx,
            ))
            .child(links)
    }

    pub(super) fn render_product_rail(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let mut shell = SidebarShell::new("regents-product-rail").width(204.0);
        let (mut grp, mut bucket) = (None, Vec::new());
        for sp in REGENTS_PRODUCTS.iter() {
            if let Some(g) = sp.sidebar_group {
                if !bucket.is_empty() {
                    shell = shell.section(grp, std::mem::take(&mut bucket), cx);
                }
                grp = Some(g);
            }
            let target = sp.slug;
            let row = NavRow::new(
                format!("regents-slug-{}", sp.slug_str),
                sp.display_title,
                cx.listener(move |t, _, w, cx| t.select_slug(target, w, cx)),
            )
            .icon(Self::product_mark(sp, 16.))
            .selected(self.st.prediction.is_none() && self.st.active_slug == target)
            .render(cx);
            bucket.push(row.into_any_element());
        }
        if !bucket.is_empty() {
            shell = shell.section(grp, bucket, cx);
        }
        shell.render(cx)
    }

    fn product_mark(spec: &RegentsProductSpec, size: f32) -> Div {
        let color = rgb(spec.accent_hex).into();
        let cells = match spec.slug {
            RegentsSlug::Gallery | RegentsSlug::Protocol => {
                return h_flex().h(px(size)).child(BrandMark::crown(size, color));
            }
            RegentsSlug::Techtree => [2, 6, 7, 8, 10, 11, 12, 13, 14, 17, 21, 22, 23], // Pine
            RegentsSlug::Keyfleet => [0, 1, 2, 5, 7, 10, 11, 12, 13, 14, 17, 19, 24],  // Key
            RegentsSlug::Patchbay => super::PATCHBAY_MARK,
            RegentsSlug::Autolaunch => [4, 7, 9, 12, 14, 15, 17, 19, 20, 21, 22, 23, 24], // Market
            RegentsSlug::Chainagent => [2, 3, 4, 7, 9, 11, 12, 13, 15, 17, 20, 21, 22],   // Links
            RegentsSlug::Siwa => [1, 2, 3, 6, 8, 10, 11, 12, 13, 14, 15, 17, 19],         // Passkey
            RegentsSlug::Defend => [0, 2, 4, 5, 6, 7, 8, 9, 11, 13, 17, 21, 23],          // Keep
            RegentsSlug::Mobile => [1, 2, 3, 6, 8, 11, 13, 16, 17, 18, 21, 22, 23],       // Handset
        };
        BrandMark::product_mark(cells, size, color)
    }

    fn gallery_heading(sp: &RegentsProductSpec, cx: &App) -> Div {
        let mode = if sp.slug == RegentsSlug::Mobile {
            "Phone pairing"
        } else if sp.local_only_capable {
            "Available offline"
        } else {
            "Public lookup"
        };
        h_flex()
            .w_full()
            .min_w_0()
            .gap_2p5()
            .child(Self::product_mark(sp, 51.))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(UiSurface::heading_sm(sp.display_title))
                    .child(UiSurface::quiet(mode, cx)),
            )
    }

    pub(super) fn stage_external_url(&mut self, url: &str, cx: &mut Context<Self>) {
        self.st.pending_external_url = Some(url.to_owned());
        cx.notify();
    }

    fn render_product_header(
        &self,
        sess: &AppSession,
        online: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        if let Some(mode) = self.st.prediction {
            let (title, sub) = match mode {
                Mode::Predict => (
                    "Cloak {Predict}",
                    "Compare local prediction markets and forecasts.",
                ),
                Mode::Chainagent => (
                    "Chainagent watches",
                    "Track live Chainagent watches and events.",
                ),
                Mode::Coinbase => (
                    "Coinbase Markets",
                    "Track live Coinbase prediction markets and forecasts.",
                ),
            };
            return PageHeader::new(title)
                .subtitle(sub)
                .mark(BrandMark::crown(30., rgb(0x0A84FF).into()))
                .render(cx)
                .id("regents-product-header");
        }
        let sp = self.st.active_slug.spec();
        let agents_btn = Btn::of(
            "regents-open-agents-modal",
            "Agents…",
            Btn::Primary,
            sess.locked && !self.st.agents_modal_open,
            cx.listener(|t, _, w, cx| {
                if t.st.agents_modal_open {
                    t.close_agents_modal(w, cx);
                } else {
                    t.st.agents_modal_open = true;
                }
                cx.notify();
            }),
        );
        let web_btn = Btn::view(
            "regents-open-web",
            format!("Open {} ↗", sp.display_title),
            Btn::Ghost,
            !online || sess.locked,
            move |t, cx| t.stage_external_url(sp.web_url, cx),
            cx,
        );
        PageHeader::new(sp.display_title)
            .subtitle(sp.detail)
            .mark(Self::product_mark(sp, 34.))
            .right(
                Btn::pair(agents_btn, web_btn)
                    .children(product_card(self.st.active_slug).map(|c| c.guide(cx))),
            )
            .render(cx)
            .id("regents-product-header")
    }

    fn render_external_browser_confirm(
        &self,
        url: &str,
        sess: &AppSession,
        online: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let (ok, target) = (cloak_core::regents_work::valid_url(url), url.to_owned());
        let cancel = cx.listener(|t, _, _, cx| {
            t.st.pending_external_url = None;
            cx.notify();
        });
        let confirm = cx.listener(move |t, _, _, cx| {
            if t.st.pending_external_url.as_ref() != Some(&target) {
                return;
            }
            t.st.pending_external_url = None;
            if ok && super::browser_session_allowed(&t.service) {
                cx.open_url(&target);
                t.st.error_notice = None;
            } else {
                t.st.error_notice = Some("This link is unavailable in this session.".into());
            }
            cx.notify();
        });
        let head = if ok {
            "Open this link in your browser?"
        } else {
            "This link isn’t an approved Regents destination."
        };
        ConfirmSheet::external_url(
            "regents-external-url-confirm",
            head,
            format!("{url} · Verify the destination URL before opening your system browser."),
            ("regents-ext-cancel", cancel),
            (
                "regents-ext-confirm",
                !ok || !online || sess.locked,
                confirm,
            ),
            cx,
        )
    }

    fn render_all_apps_gallery(
        &self,
        sess: &AppSession,
        online: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let pins = self.shell.pinned_sphere_apps(cx);
        let mut apps: Vec<_> = REGENTS_PRODUCTS
            .iter()
            .filter(|p| p.slug != RegentsSlug::Gallery)
            .map(|p| (p, format!("regents.{}", p.slug_str)))
            .collect();
        apps.sort_by_key(|(_, k)| !pins.contains(k));
        let cards: Vec<(String, Stateful<Div>)> = apps
            .into_iter()
            .map(|(sp, key)| {
                let (target, web_url) = (sp.slug, sp.web_url);
                let shell = self.shell.clone();
                let (card, actions) = gallery::card(
                    UiSurface::card(format!("regents-card-box-{}", sp.slug_str), cx),
                    move |key, cx| shell.toggle_sphere_pin(key, cx),
                    (&pins, key),
                    sp.display_title,
                    (format!("regents-card-{}", sp.slug_str), "Open"),
                    cx,
                    move |t, w, cx| t.select_slug(target, w, cx),
                );
                let web = gallery::icon(
                    format!("regents-website-{}", sp.slug_str),
                    format!("Review {} website", sp.display_title),
                    LucideIcon::ArrowUpRight,
                )
                .disabled(!online || sess.locked)
                .on_click(cx.listener(move |t, _, _, cx| {
                    cx.stop_propagation();
                    t.stage_external_url(web_url, cx);
                }));
                let tile = card
                    .child(Self::gallery_heading(sp, cx))
                    .child(UiSurface::quiet(Format::end_truncate(sp.detail, 88), cx))
                    .child(
                        actions
                            .mt_auto()
                            .justify_end()
                            .child(web)
                            .children(product_card(target).map(|c| c.info_button())),
                    );
                (
                    format!("{} {} {}", sp.display_title, sp.slug_str, sp.detail).to_lowercase(),
                    tile,
                )
            })
            .collect();
        let count = cards.len();
        UiSurface::col()
            .id("regents-all-apps-gallery")
            .gap_4()
            .when(!self.st.drafts.is_empty(), |c| {
                let btns = self.st.drafts.values().map(|d| {
                    let s = d.slug;
                    let lbl = format!(
                        "{}: {}",
                        s.spec().display_title,
                        Format::end_truncate(&d.title, 28)
                    );
                    Btn::act(
                        format!("regents-resume-draft-{}", s.slug()),
                        lbl,
                        Btn::Ghost,
                        cx.listener(move |t, _, w, cx| {
                            t.select_slug(s, w, cx);
                            t.open_draft_editor(w, cx);
                        }),
                    )
                });
                c.child(UiSurface::section_header(
                    "Drafts · This session only",
                    Some("Saved only in memory until copied or opened in Local Chat.".into()),
                    cx,
                ))
                .child(UiSurface::row_wrap().gap_2().children(btns))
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
                .heading("Regents Apps", Some(count)),
            )
            .child(self.render_regents_account_card(sess, cx))
            .child(self.render_phone_companion_card(sess, cx))
    }

    fn search_field(&self, cx: &App) -> Option<Div> {
        let input = self.st.inputs.search.as_ref()?;
        Some(
            SearchInput::labeled("regents-inline-search", input, "Search Regents", None, cx)
                .flex_1()
                .min_w(px(140.))
                .max_w(px(280.)),
        )
    }

    fn render_product_controls(
        &self,
        online: bool,
        locked: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let sp = self.st.active_slug.spec();
        let patchbay = sp.slug == RegentsSlug::Patchbay;
        let length = self.st.filter_query.trim().chars().count();
        let dis = locked
            || self.st.busy_label.is_some()
            || !(sp.local_only_capable || online)
            || (patchbay && !(1..=120).contains(&length));
        let lookup = |id: ElementId, lbl: &'static str, k, cx: &mut Context<Self>| {
            let missing_fleet =
                sp.alt_op == Some(("pulse", lbl)) && self.selected_fleet().is_none();
            Btn::view(
                id,
                lbl,
                k,
                dis || missing_fleet,
                move |t, cx| t.run_lookup(lbl, cx),
                cx,
            )
        };
        let lanes = ["All lanes", "Skills", "Models", "Environments", "Evals"].map(|l| (l, l));
        UiSurface::bar()
            .id("regents-product-controls")
            .when(patchbay, |el| el.children(self.search_field(cx)))
            .when(patchbay && length > 120, |el| {
                el.child(UiSurface::quiet("120 characters max", cx))
            })
            .child(lookup(
                format!("regents-op-{}", sp.primary_op).into(),
                sp.primary_action_label,
                Btn::Primary,
                cx,
            ))
            .when_some(sp.alt_op, |el, (_, lbl)| {
                el.child(lookup("regents-alt-lookup".into(), lbl, Btn::Ghost, cx))
            })
            .when(self.st.active_slug == RegentsSlug::Techtree, |el| {
                el.child(SectionTabs::view_choices(
                    "tt-lane",
                    &lanes,
                    self.techtree_lane,
                    |t, lane, cx| {
                        t.techtree_lane = lane;
                        t.reset_scroll();
                        cx.notify();
                    },
                    cx,
                ))
            })
            .when_some(sp.draft_label, |el, lbl| {
                let txt = if self.st.drafts.contains_key(&sp.slug) {
                    "Review draft"
                } else {
                    lbl
                };
                el.child(Btn::act(
                    "regents-toggle-draft",
                    txt,
                    Btn::Ghost,
                    cx.listener(|t, _, w, cx| {
                        if t.st.draft_editor_slug == Some(t.st.active_slug) {
                            t.close_draft_editor();
                            cx.notify();
                        } else {
                            t.open_draft_editor(w, cx);
                        }
                    }),
                ))
            })
            .when_some(self.st.busy_label.clone(), |el, busy| {
                el.child(UiSurface::quiet(busy, cx)).child(Btn::v_ghost(
                    "regents-cancel-lookup",
                    "Cancel",
                    |t, cx| {
                        t.invalidate_in_flight();
                        t.st.status_notice = Some("Lookup cancelled.".into());
                        cx.notify();
                    },
                    cx,
                ))
            })
    }

    fn render_local_draft_editor(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let slug = self.st.active_slug;
        let bar = ActionBar::new("regents-draft-actions")
            .primary(Btn::v_primary(
                "regents-draft-done",
                "Save Draft",
                false,
                Self::save_active_draft,
                cx,
            ))
            .secondary(Btn::v_ghost(
                "regents-draft-copy",
                "Copy Reviewed Text",
                Self::copy_active_draft,
                cx,
            ))
            .secondary(Btn::v_ghost(
                "regents-draft-discard",
                "Discard",
                move |t, cx| {
                    t.st.drafts.remove(&slug);
                    t.close_draft_editor();
                    cx.notify();
                },
                cx,
            ))
            .render(cx);
        UiSurface::card("regents-local-draft-card", cx)
            .child(UiSurface::heading_xs("Local Draft · This session only"))
            .child(UiSurface::quiet(
                "Nothing has been sent. Opening a website leaves your draft safely on this device.",
                cx,
            ))
            .when_some(self.st.inputs.draft_title.as_ref(), |el, i| {
                el.child(Input::new(i).id("regents-draft-title-input").w_full())
            })
            .when_some(self.st.inputs.draft_body.as_ref(), |el, i| {
                el.child(Input::new(i).id("regents-draft-body-input").w_full())
            })
            .child(bar)
    }

    fn render_product_results_section(
        &self,
        mode: BreakUiMode,
        online: bool,
        compact: bool,
        rem_scale: f32,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let results = self.filtered_results(mode);
        let (shown, total) = (results.len(), self.total_slug_results());
        let count = Format::plural(total, "result", "results");
        let count_lbl = if shown == total {
            count
        } else {
            format!("{shown} of {count}")
        };
        let empty = EmptyState::new(
            "regents-empty-results",
            if total > 0 {
                "No matching results"
            } else {
                "No results yet"
            },
            match self.st.active_slug {
                _ if total > 0 => "Clear your filters to see all results.",
                RegentsSlug::Siwa => "Check local identities or open Agents to add one.",
                RegentsSlug::Defend => "Choose a repair record to check on this device.",
                RegentsSlug::Patchbay if online => "No matches. Try another topic.",
                RegentsSlug::Keyfleet if online => {
                    "Browse fleets, then select one to read its activity."
                }
                slug if !online && slug.spec().draft_label.is_some() => {
                    "Draft locally while lookups are paused."
                }
                _ if !online => "Public lookups are paused.",
                _ => "Use the lookup above to load results.",
            },
        );
        let (row_h, selected) = (84.0 * rem_scale, self.st.selected_result_id.clone());
        let max_h = (shown.min(6) as f32 * row_h).max(168.0 * rem_scale);
        let list = VirtualList::uniform_or_empty(
            format!("regents-vlist-{}", self.st.active_slug.slug()),
            cx.entity(),
            (shown, row_h, max_h),
            Some(&self.scroll_handle),
            empty,
            move |_, ix, _, cx| {
                let it = &results[ix];
                Self::result_row(it, ix, selected.as_ref() == Some(&it.id), compact, cx)
                    .into_any_element()
            },
            cx,
        );
        UiSurface::col()
            .id("regents-results-section")
            .when_some(self.selected_result(), |el, sel| {
                let acts = UiSurface::row_wrap()
                    .gap_2()
                    .when_some(sel.drill_op, |r, op| {
                        r.child(Btn::view(
                            format!("regents-drill-{op}"),
                            format!("Inspect ({op})"),
                            Btn::Ghost,
                            !online,
                            |t, cx| t.run_lookup("Inspect details", cx),
                            cx,
                        ))
                    })
                    .when(!sel.url.is_empty(), |r| {
                        r.child(Btn::view(
                            "regents-selected-open-url",
                            "Open source ↗",
                            Btn::Ghost,
                            !online,
                            move |t, cx| t.stage_external_url(&sel.url, cx),
                            cx,
                        ))
                    });
                el.child(
                    UiSurface::card("regents-selected-result-card", cx)
                        .gap_1p5()
                        .child(UiSurface::heading_sm(sel.title))
                        .when(!sel.detail.is_empty(), |c| {
                            c.child(UiSurface::quiet(sel.detail, cx))
                        })
                        .child(acts),
                )
            })
            .child(
                UiSurface::bar()
                    .when(self.st.active_slug != RegentsSlug::Patchbay, |el| {
                        el.children(self.search_field(cx))
                    })
                    .child(
                        div()
                            .ml_auto()
                            .flex_shrink_0()
                            .child(UiSurface::quiet(count_lbl, cx)),
                    ),
            )
            .child(list)
    }

    fn result_row(
        it: &RegentsResultItem,
        ix: usize,
        active: bool,
        compact: bool,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let (t_cap, d_cap) = if compact { (32, 38) } else { (76, 88) };
        let select = || {
            let id = it.id.clone();
            cx.listener(move |t, _: &ClickEvent, _, cx| {
                t.st.selected_result_id = Some(id.clone());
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
                    Format::end_truncate(&it.kind, 18),
                    it.updated_label
                ),
                cx,
            ))
            .child(Btn::act(
                format!("regents-select-{ix}-{}", it.id),
                if active { "Selected" } else { "Inspect" },
                Btn::Ghost,
                select(),
            ));
        let sub = (!it.detail.is_empty()).then(|| Format::end_truncate(&it.detail, d_cap).into());
        VirtualList::selectable_row(
            format!("regents-row-{ix}-{}", it.id),
            80.0,
            active,
            (Format::end_truncate(&it.title, t_cap).into(), sub, None),
            right,
            select(),
            cx,
        )
    }

    fn render_ask_agent_footer(
        &self,
        sess: &AppSession,
        mode: BreakUiMode,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let title = self.st.active_slug.spec().display_title;
        let selected = self.selected_result();
        let has_sel = selected.is_some();
        let include_quote = self.st.ask_include_source && has_sel;
        let prompt = if include_quote && let Some(ref r) = selected {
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
        let ask_disabled = !self.ask_local_chat_available(sess, mode, &prompt, cx);
        let topic = match selected.filter(|_| include_quote) {
            Some(r) => format!(
                "Draft: explain “{}” ({title}) with quote. Review before sending.",
                Format::end_truncate(&r.title, 36)
            ),
            None => format!("Draft: get started with {title}. Review before sending."),
        };
        let ask = Btn::v_win(
            "regents-ask-agent-btn",
            format!("Draft {title} in Local Chat"),
            Btn::Primary,
            ask_disabled,
            move |t, w, cx| t.open_ask_in_local_chat(prompt.clone(), w, cx),
            cx,
        );
        let controls: AnyElement = if has_sel {
            let toggle = Btn::v_toggle(
                "regents-ask-quote-toggle",
                "Include selected quote",
                include_quote,
                |t, cx| {
                    t.st.ask_include_source = !t.st.ask_include_source;
                    cx.notify();
                },
                cx,
            )
            .disabled(ask_disabled);
            Btn::pair(toggle, ask).into_any_element()
        } else {
            ask.into_any_element()
        };
        UiSurface::bar()
            .id("regents-ask-footer")
            .pt_3()
            .gap_3()
            .justify_between()
            .border_t_1()
            .border_color(cx.theme().border)
            .child(UiSurface::quiet(topic, cx))
            .child(controls)
    }
}
