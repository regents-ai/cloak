//! Bundled offline Help -> Cloak Guide reader (`F1`, PRD Rev 1 §12).

use crate::spheres::settings::ExternalConfirmOrigin;
use crate::workspace::WorkspaceWindow;
use cloak_desktop_service::GuideLinkTarget;
use cloak_desktop_service::offline_docs::{guide_heading_anchor_slug, parse_guide_heading_line};
use cloak_ui_kit::{
    Btn, Format, NavRow, NoticeTone, PageHeader, PostureBanner, SearchInput, SidebarShell,
    ThemeTokens, UiSurface,
};
use gpui_kit::component::{
    ActiveTheme as _, h_flex,
    scroll::ScrollableElement as _,
    text::{TextView, TextViewState},
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::collections::BTreeMap;

#[derive(Debug, Clone)]
struct HelpHistoryMeta {
    key: String,
    anchor: Option<String>,
    scroll: PendingHelpScroll,
}

#[derive(Debug, Clone, Copy)]
enum PendingHelpScroll {
    Offset(Point<Pixels>),
    Section(usize),
}

#[derive(Default)]
struct HelpUiState {
    scroll_handle: ScrollHandle,
    nav_scroll: ScrollHandle,
    toc_scroll: ScrollHandle,
    toc_open: bool,
    active_anchor: Option<String>,
    hovered_link: Option<SharedString>,
    back: Vec<HelpHistoryMeta>,
    forward: Vec<HelpHistoryMeta>,
    pending_scroll: Option<PendingHelpScroll>,
}

impl HelpUiState {
    fn location(&self, key: &str) -> HelpHistoryMeta {
        HelpHistoryMeta {
            key: key.to_owned(),
            anchor: self.active_anchor.clone(),
            scroll: self
                .pending_scroll
                .unwrap_or_else(|| PendingHelpScroll::Offset(self.scroll_handle.offset())),
        }
    }
}

cloak_ui_kit::impl_window_store_global!(HelpUiGlobal, HelpUiState);

impl HelpUiGlobal {
    fn bind(window_id: &str, window: &mut Window, cx: &mut App) {
        cloak_ui_kit::WindowStore::ensure_eviction::<HelpUiState, Self>(window_id, window, cx);
    }
    fn state<'a>(window_id: &str, cx: &'a App) -> Option<&'a HelpUiState> {
        cx.try_global::<Self>()?.inner.windows.get(window_id)
    }
    fn state_mut<'a>(window_id: &str, cx: &'a mut App) -> &'a mut HelpUiState {
        cx.default_global::<Self>().inner.entry_mut(window_id)
    }
}

#[derive(Debug, Clone, Default)]
struct MarkdownSection {
    anchor: Option<String>,
    markdown: String,
}

fn split_markdown_sections(md: &str) -> Vec<MarkdownSection> {
    let (mut sections, mut cur) = (Vec::new(), MarkdownSection::default());
    let (mut slugs, mut in_fence) = (BTreeMap::<String, usize>::new(), None::<&str>);
    for (i, line) in md.lines().enumerate() {
        let trimmed = line.trim_start();
        if let Some(fence) = in_fence {
            if trimmed.starts_with(fence) {
                in_fence = None;
            }
        } else if let Some(fence) = ["```", "~~~"].into_iter().find(|&m| trimmed.starts_with(m)) {
            in_fence = Some(fence);
        } else if let Some((markdown, title, explicit)) = parse_guide_heading_line(trimmed) {
            if i > 0 {
                sections.push(cur);
            }
            let base = explicit.unwrap_or_else(|| guide_heading_anchor_slug(&title));
            let anchor = (!base.is_empty()).then(|| {
                let n = slugs.entry(base.clone()).or_default();
                *n += 1;
                if *n == 1 {
                    base
                } else {
                    format!("{base}-{}", *n - 1)
                }
            });
            cur = MarkdownSection {
                anchor,
                markdown: if i == 0 && trimmed.starts_with("# ") {
                    String::new()
                } else {
                    markdown
                },
            };
            continue;
        }
        if i > 0 {
            cur.markdown.push('\n');
        }
        cur.markdown.push_str(line);
    }
    sections.push(cur);
    sections
}

#[derive(IntoElement)]
struct HelpGuideSurface {
    parent: Entity<WorkspaceWindow>,
}

impl RenderOnce for HelpGuideSurface {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let win_id = self.parent.read(cx).window_id.clone();
        HelpUiGlobal::bind(&win_id, window, cx);
        self.parent
            .update(cx, |this, cx| this.render_help_guide_body(window, cx))
    }
}

impl WorkspaceWindow {
    pub fn is_help_open(&self) -> bool {
        self.help_open
    }
    pub fn active_help_key(&self) -> &str {
        &self.help_active_key
    }
    pub fn active_help_anchor(&self, cx: &App) -> Option<String> {
        HelpUiGlobal::state(&self.window_id, cx).and_then(|st| st.active_anchor.clone())
    }
    pub(crate) fn help_can_go_back(&self, cx: &App) -> bool {
        HelpUiGlobal::state(&self.window_id, cx).is_some_and(|st| !st.back.is_empty())
    }
    pub(crate) fn help_can_go_forward(&self, cx: &App) -> bool {
        HelpUiGlobal::state(&self.window_id, cx).is_some_and(|st| !st.forward.is_empty())
    }
    pub fn help_scroll_offset(&self, cx: &App) -> Point<Pixels> {
        HelpUiGlobal::state(&self.window_id, cx)
            .map(|st| st.scroll_handle.offset())
            .unwrap_or_default()
    }
    pub fn open_help_guide(&mut self, key: Option<&str>, w: &mut Window, cx: &mut Context<Self>) {
        self.open_help_guide_at(key, None, w, cx);
    }

    pub fn open_help_guide_at(
        &mut self,
        key: Option<&str>,
        anchor: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        HelpUiGlobal::bind(&self.window_id, window, cx);
        let has_back = HelpUiGlobal::state(&self.window_id, cx).is_some_and(|s| !s.back.is_empty());
        let record_history = self.help_open || has_back;
        self.help_open = true;
        self.sync_chat_visibility(cx);
        if key.is_some() || anchor.is_some() {
            let target = key
                .map(|k| {
                    self.help_catalog
                        .resolve_page_key(k)
                        .map_or(k, |p| p.key.as_str())
                })
                .unwrap_or(self.help_active_key.as_str())
                .to_owned();
            self.navigate_help_page_anchor_inner(&target, anchor, record_history, cx);
        }
        window.focus(&self.help_search_input.focus_handle(cx), cx);
        cx.notify();
    }

    pub fn close_help_guide(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.help_open = false;
        self.sync_chat_visibility(cx);
        self.clear_shared_external_browser_confirm(ExternalConfirmOrigin::Help, cx);
        window.focus(&self.window_focus, cx);
        cx.notify();
    }

    pub fn set_help_search_query(
        &mut self,
        query: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.help_search_input
            .update(cx, |inp, cx| inp.set_value(query.to_owned(), window, cx));
        cx.notify();
    }

    pub fn navigate_help_page(&mut self, key: &str, cx: &mut Context<Self>) {
        self.navigate_help_page_anchor(key, None, cx);
    }

    pub fn navigate_help_page_anchor(
        &mut self,
        key: &str,
        anchor: Option<String>,
        cx: &mut Context<Self>,
    ) -> bool {
        self.navigate_help_page_anchor_inner(key, anchor, true, cx)
    }

    fn help_section_index(&self, key: &str, anchor: &str) -> Option<usize> {
        split_markdown_sections(self.help_catalog.page_markdown(key).unwrap_or_default())
            .iter()
            .position(|sec| sec.anchor.as_deref() == Some(anchor))
    }

    fn navigate_help_page_anchor_inner(
        &mut self,
        key: &str,
        anchor: Option<String>,
        record_history: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.help_catalog.page_meta(key).is_none() {
            return false;
        }
        let norm_anchor = anchor
            .map(|a| a.trim().trim_start_matches('#').to_ascii_lowercase())
            .filter(|a| !a.is_empty());
        let section_ix = norm_anchor
            .as_deref()
            .and_then(|a| self.help_section_index(key, a));
        let st = HelpUiGlobal::state_mut(&self.window_id, cx);
        st.toc_open = false;
        if self.help_active_key != key || st.active_anchor != norm_anchor {
            if record_history {
                st.back.push(st.location(&self.help_active_key));
                st.forward.clear();
            }
            st.active_anchor = norm_anchor.clone();
            st.hovered_link = None;
            st.pending_scroll = Some(section_ix.map_or(
                PendingHelpScroll::Offset(Point::default()),
                PendingHelpScroll::Section,
            ));
            self.help_active_key = key.to_owned();
            self.clear_shared_external_browser_confirm(ExternalConfirmOrigin::Help, cx);
        } else if let Some(ix) = section_ix {
            st.pending_scroll = Some(PendingHelpScroll::Section(ix));
        }
        self.help_link_notice = norm_anchor
            .filter(|_| section_ix.is_none())
            .map(|a| format!("Section '#{a}' was not found on this page — showing top of page."));
        cx.notify();
        true
    }

    pub fn help_go_back(&mut self, cx: &mut Context<Self>) {
        self.step_help_history(false, cx);
    }
    pub fn help_go_forward(&mut self, cx: &mut Context<Self>) {
        self.step_help_history(true, cx);
    }

    fn step_help_history(&mut self, forward: bool, cx: &mut Context<Self>) {
        let st = HelpUiGlobal::state_mut(&self.window_id, cx);
        let Some(meta) = (if forward {
            st.forward.pop()
        } else {
            st.back.pop()
        }) else {
            return;
        };
        let cur = st.location(&self.help_active_key);
        if forward {
            st.back.push(cur);
        } else {
            st.forward.push(cur);
        }
        st.toc_open = false;
        st.pending_scroll = Some(meta.scroll);
        st.active_anchor = meta.anchor;
        st.hovered_link = None;
        self.help_active_key = meta.key;
        self.help_link_notice = None;
        self.clear_shared_external_browser_confirm(ExternalConfirmOrigin::Help, cx);
        cx.notify();
    }

    pub fn handle_help_link_click(
        &mut self,
        href: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let offline = self.session.read(cx).offline_session_enforced;
        let target = self
            .help_catalog
            .resolve_link_from(&self.help_active_key, href, offline);
        let copy_only = matches!(target, GuideLinkTarget::ExternalCopyOnly { .. });
        match target {
            GuideLinkTarget::InternalPage { key, anchor } => {
                self.navigate_help_page_anchor(&key, anchor, cx);
            }
            GuideLinkTarget::AppRoute { url } => {
                if self.apply_deep_link(&url, window, cx) {
                    self.clear_shared_external_browser_confirm(ExternalConfirmOrigin::Help, cx);
                    if !self.help_open {
                        self.help_link_notice = None;
                    }
                } else {
                    self.help_open = true;
                    self.sync_chat_visibility(cx);
                    self.help_link_notice = Some(format!(
                        "Could not open app route '{url}' — keeping Cloak Guide open."
                    ));
                    cx.notify();
                }
            }
            GuideLinkTarget::ExternalCopyOnly { url }
            | GuideLinkTarget::ExternalConfirm { url } => {
                let res = self.open_shared_external_browser_confirm(
                    ExternalConfirmOrigin::Help,
                    &url,
                    copy_only,
                    window,
                    cx,
                );
                self.help_link_notice = if copy_only {
                    Some(format!(
                        "Strict Offline is active — external link not opened ({url}). Use Copy Link below."
                    ))
                } else {
                    res.err().map(|e| format!("Blocked link: {e}"))
                };
                cx.notify();
            }
            GuideLinkTarget::Blocked { reason } => {
                self.clear_shared_external_browser_confirm(ExternalConfirmOrigin::Help, cx);
                self.help_link_notice = Some(format!("Blocked link: {reason}"));
                cx.notify();
            }
        }
    }

    pub(crate) fn render_help_guide_surface(&self, cx: &mut Context<Self>) -> impl IntoElement {
        HelpGuideSurface {
            parent: cx.entity(),
        }
    }

    fn render_help_guide_body(&self, window: &mut Window, cx: &mut Context<Self>) -> Stateful<Div> {
        let sess = self.session.read(cx).clone();
        let query = self.help_search_input.read(cx).value().to_string();
        let hits = self.help_catalog.search(&query);
        let no_hits = hits.is_empty() && !query.trim().is_empty();
        let active_meta = self.help_catalog.page_meta(&self.help_active_key);
        let md = self
            .help_catalog
            .page_markdown(&self.help_active_key)
            .unwrap_or("Page unavailable in offline bundle.");
        let article_id = self.help_active_key.replace('/', "-");
        let sections = split_markdown_sections(md)
            .into_iter()
            .enumerate()
            .map(|(ix, sec)| {
                let text = window.use_keyed_state(
                    format!("help-article-sec-{article_id}-{ix}"),
                    cx,
                    |_, cx| TextViewState::markdown(&sec.markdown, cx),
                );
                (sec.anchor, text)
            })
            .collect::<Vec<_>>();
        let parsing = sections.iter().any(|(_, text)| text.read(cx).is_parsing());

        let st = HelpUiGlobal::state_mut(&self.window_id, cx);
        let (nav_scroll, toc_scroll) = (st.nav_scroll.clone(), st.toc_scroll.clone());
        let (scroll_handle, active_anchor, hovered_link, can_back, can_fwd) = (
            st.scroll_handle.clone(),
            st.active_anchor.clone(),
            st.hovered_link.clone(),
            !st.back.is_empty(),
            !st.forward.is_empty(),
        );
        let headings = active_meta.map_or(&[][..], |p| p.headings.as_slice());
        let headings = if md.starts_with("# ") {
            headings.get(1..).unwrap_or_default()
        } else {
            headings
        };
        let toc_open = st.toc_open;
        if let Some(scroll) = st.pending_scroll {
            let selected = headings
                .iter()
                .position(|h| active_anchor.as_ref() == Some(&h.anchor));
            toc_scroll.scroll_to_item(selected.unwrap_or(0));
            // Large Markdown sections have no height until their background parse completes.
            if !parsing {
                match scroll {
                    PendingHelpScroll::Offset(off) => scroll_handle.set_offset(off),
                    PendingHelpScroll::Section(ix) => scroll_handle.scroll_to_item(ix),
                }
                st.pending_scroll = None;
            }
        }

        let pending_ext = self.pending_shared_external_browser(ExternalConfirmOrigin::Help, cx);
        let narrow = window.viewport_size().width < px(640.);
        let degraded = if self.help_catalog.degraded_manifest {
            Some("Offline guide metadata degraded — showing compiled-in recovery guide.")
        } else if self.help_catalog.degraded_index {
            Some("Search index degraded — browsing all bundled pages remains available.")
        } else {
            None
        };

        let nav_items: Vec<AnyElement> = hits
            .into_iter()
            .take(60)
            .map(|hit| {
                let (id, sel, key, anchor) = (
                    format!("help-page-{}", hit.key.replace('/', "-")),
                    hit.key == self.help_active_key,
                    hit.key,
                    hit.matched_anchor,
                );
                let row = NavRow::new(
                    id,
                    hit.title,
                    cx.listener(move |this, _, _, cx| {
                        this.navigate_help_page_anchor(&key, anchor.clone(), cx);
                    }),
                )
                .meta(hit.group)
                .selected(sel)
                .render(cx);
                match hit.matched_snippet.filter(|_| !query.trim().is_empty()) {
                    Some(snip) => v_flex()
                        .w_full()
                        .min_w_0()
                        .gap_0p5()
                        .child(row)
                        .child(
                            gpui_kit::component::label::Label::new(snip)
                                .highlights(query.trim())
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .w_full()
                                .min_w_0()
                                .px_2()
                                .pb_1(),
                        )
                        .into_any_element(),
                    None => row.into_any_element(),
                }
            })
            .collect();

        let mut sidebar = SidebarShell::new("help-nav-column")
            .scroll_handle("help-nav-column-scroll", nav_scroll)
            .width(280.0)
            .full_width(narrow)
            .title(format!(
                "Cloak Guide ({})",
                Format::plural(self.help_catalog.pages.len(), "page", "pages")
            ))
            .header_action(Btn::ghost(
                "help-close",
                "Close",
                cx.listener(|this, _, w, cx| this.close_help_guide(w, cx)),
            ))
            .search(SearchInput::labeled(
                "help-search-input",
                &self.help_search_input,
                "Search Help",
                None,
                cx,
            ));
        if let Some(msg) = degraded {
            sidebar = sidebar.sub_header(
                PostureBanner::new(NoticeTone::SecurityOrange, "Offline Guide Notice")
                    .body(msg)
                    .render(cx),
            );
        }
        let nav_col = sidebar
            .section(None, nav_items, cx)
            .render(cx)
            .when(narrow, |col| col.max_h(px(210.)));

        let title = active_meta.map_or_else(|| "Cloak Guide".into(), |p| p.title.clone());
        let hist_btn = |fwd: bool, enabled: bool| {
            let (id, lbl) = if fwd {
                ("help-forward", "Forward")
            } else {
                ("help-back", "Back")
            };
            Btn::of(
                id,
                lbl,
                Btn::Ghost,
                !enabled,
                cx.listener(move |this, _, _, cx| this.step_help_history(fwd, cx)),
            )
        };
        let article_header = PageHeader::new(title)
            .compact()
            .subtitle(format!(
                "Cloak {} · Offline guide",
                crate::updater::current_bundle_identity(cx).display_version()
            ))
            .right(Btn::pair(
                hist_btn(false, can_back),
                hist_btn(true, can_fwd),
            ))
            .render(cx)
            .pb_2()
            .border_b_1()
            .border_color(cx.theme().border);

        let article_col = v_flex()
            .id("help-article-column")
            .flex_1()
            .min_w_0()
            .min_h_0()
            .h_full()
            .gap_2()
            .child(article_header)
            .when(!headings.is_empty(), |el| {
                el.child(h_flex().child(Btn::choice(
                    "help-toc-toggle",
                    "On this page",
                    toc_open,
                    cx.listener(|this, _, _, cx| {
                        let st = HelpUiGlobal::state_mut(&this.window_id, cx);
                        st.toc_open = !st.toc_open;
                        cx.notify();
                    }),
                )))
            })
            .when(toc_open && !headings.is_empty(), |el| {
                let toc = headings.iter().map(|h| {
                    let (key, anchor) = (self.help_active_key.clone(), h.anchor.clone());
                    Btn::choice(
                        format!("help-toc-{}", h.anchor),
                        h.title.clone(),
                        active_anchor.as_ref() == Some(&h.anchor),
                        cx.listener(move |this, _, _, cx| {
                            this.navigate_help_page_anchor(&key, Some(anchor.clone()), cx);
                        }),
                    )
                    .min_h(px(24.))
                    .accessibility_label(h.title.clone())
                    .tooltip(h.title.clone())
                });
                el.child(
                    UiSurface::row_wrap()
                        .id("help-section-jumps")
                        .w_full()
                        .max_h(window.viewport_size().height * 0.16)
                        .overflow_y_scroll()
                        .flex_shrink_0()
                        .gap_1p5()
                        .children(toc)
                        .track_scroll(&toc_scroll)
                        .vertical_scrollbar(&toc_scroll),
                )
            })
            .when_some(pending_ext, |el, ext| {
                el.child(self.render_external_browser_confirm_card(
                    ExternalConfirmOrigin::Help,
                    narrow,
                    &sess,
                    &ext,
                    |this, msg, cx| {
                        this.help_link_notice = msg;
                        cx.notify();
                    },
                    cx,
                ))
            })
            .when_some(self.help_link_notice.clone(), |el, note| {
                let dismiss = Btn::v_ghost(
                    "help-notice-dismiss",
                    "Dismiss",
                    |this, cx| {
                        this.help_link_notice = None;
                        cx.notify();
                    },
                    cx,
                );
                el.child(
                    PostureBanner::new(NoticeTone::InfoBlue, note)
                        .action(dismiss)
                        .render(cx)
                        .id("help-link-notice")
                        .flex_shrink_0(),
                )
            })
            .child(
                v_flex()
                    .id("help-markdown-scroll")
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .overflow_y_scroll()
                    .track_scroll(&scroll_handle)
                    .p_2()
                    .gap_2()
                    .children(sections.into_iter().enumerate().map(|(ix, sec)| {
                        let (anchor, text) = sec;
                        let is_target = active_anchor.is_some() && anchor == active_anchor;
                        let (w_click, w_hover) = (cx.weak_entity(), cx.weak_entity());
                        div()
                            .id(("help-section-wrap", ix))
                            .w_full()
                            .min_w_0()
                            .when(is_target, |el| {
                                el.pl_2()
                                    .border_l_2()
                                    .border_color(cx.theme().primary)
                                    .rounded(px(ThemeTokens::RADIUS_INPUT))
                            })
                            .child(
                                TextView::new(&text)
                                    .selectable(true)
                                    .on_link_hover(move |href, _, cx| {
                                        let next = href.cloned();
                                        let _ = w_hover.update(cx, |this, cx| {
                                            let st = HelpUiGlobal::state_mut(&this.window_id, cx);
                                            if st.hovered_link != next {
                                                st.hovered_link = next;
                                                cx.notify();
                                            }
                                        });
                                    })
                                    .on_link_click(move |href, _, window, cx| {
                                        let _ = w_click.update(cx, |this, cx| {
                                            this.handle_help_link_click(href, window, cx);
                                        });
                                    }),
                            )
                    })),
            )
            .when_some(hovered_link, |el, href| {
                el.child(UiSurface::link_hover_bar(
                    "help-link-hover-preview",
                    help_link_badge(&href),
                    &href,
                    cx,
                ))
            });

        (if narrow { v_flex() } else { h_flex() })
            .id("cloak-offline-help-surface")
            .size_full()
            .min_w_0()
            .p_3()
            .gap_3()
            .child(nav_col)
            .when_else(
                no_hits,
                |el| {
                    el.child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_3()
                            .p_3()
                            .child(UiSurface::heading_sm("No guide results"))
                            .child(Btn::pair(
                                Btn::ghost(
                                    "help-clear-search",
                                    "Clear Search",
                                    cx.listener(|this, _, w, cx| {
                                        this.set_help_search_query("", w, cx);
                                        w.focus(&this.help_search_input.focus_handle(cx), cx);
                                    }),
                                ),
                                Btn::ghost(
                                    "help-open-local",
                                    "Local Guide",
                                    cx.listener(|this, _, w, cx| {
                                        this.set_help_search_query("", w, cx);
                                        this.navigate_help_page("cloak/local/models", cx);
                                    }),
                                ),
                            )),
                    )
                },
                |el| el.child(article_col),
            )
    }
}

fn help_link_badge(href: &str) -> &'static str {
    if href.starts_with('#') {
        "Section"
    } else if href.starts_with("cloak://") {
        "App route"
    } else if href.starts_with("http://") || href.starts_with("https://") {
        "External · confirms before opening"
    } else {
        "Offline guide"
    }
}
