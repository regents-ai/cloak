//! Bundled offline Help -> Cloak Guide reader (`F1`, PRD Rev 1 §12).
//!
//! Renders all 52 canonical Cloak Guide pages + Desktop Supplements directly from the binary
//! via GPUI Kit `TextView::markdown` with:
//! - intercepted local navigation and `#anchor` section jumping,
//! - Back/Forward history scroll-position preservation,
//! - honest `AppRoute` handling (never closes Help if navigation fails),
//! - working `ExternalCopyOnly` clipboard copy + shared `ExternalBrowserConfirmState` dialog,
//! - per-window state evicted cleanly via `cx.on_window_closed`, and responsive 320px layout.

use crate::spheres::settings::ExternalConfirmOrigin;
use crate::workspace::WorkspaceWindow;
use cloak_desktop_service::GuideLinkTarget;
use cloak_desktop_service::offline_docs::{guide_heading_anchor_slug, parse_guide_heading_line};
use cloak_ui_kit::{human_plural, link_hover_bar, quiet_value, section_heading_sm};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::Input,
    text::TextView,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::collections::BTreeMap;

#[derive(Debug, Clone)]
struct HelpHistoryMeta {
    key: String,
    anchor: Option<String>,
    scroll_offset: Point<Pixels>,
}

#[derive(Debug, Clone, Copy)]
enum PendingHelpScroll {
    Offset(Point<Pixels>),
    Section(usize),
}

#[derive(Default)]
struct HelpUiState {
    scroll_handle: ScrollHandle,
    active_anchor: Option<String>,
    hovered_link: Option<SharedString>,
    back_meta: Vec<HelpHistoryMeta>,
    forward_meta: Vec<HelpHistoryMeta>,
    pending_scroll: Option<PendingHelpScroll>,
}

impl HelpUiState {
    fn location(&self, key: &str) -> HelpHistoryMeta {
        HelpHistoryMeta {
            key: key.to_owned(),
            anchor: self.active_anchor.clone(),
            scroll_offset: self.scroll_handle.offset(),
        }
    }
}

cloak_ui_kit::impl_window_store_global!(HelpUiGlobal, HelpUiState);

impl HelpUiGlobal {
    fn bind_window_close(window_id: &str, window: &mut Window, cx: &mut App) {
        cloak_ui_kit::ensure_global_window_eviction::<HelpUiState, Self>(window_id, window, cx);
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

/// Splits Markdown into heading-delimited sections (ignoring fenced code blocks) so each
/// `#anchor` (auto-slugged or explicit `{#anchor}`) maps to a scrollable child index.
fn split_markdown_sections(md: &str) -> Vec<MarkdownSection> {
    let mut sections = Vec::new();
    let mut current = MarkdownSection::default();
    let mut seen_slugs = BTreeMap::<String, usize>::new();
    let mut in_fence: Option<&str> = None;

    for (index, line) in md.lines().enumerate() {
        let trimmed = line.trim_start();
        if let Some(fence) = in_fence {
            if trimmed.starts_with(fence) {
                in_fence = None;
            }
        } else if let Some(fence) = ["```", "~~~"]
            .into_iter()
            .find(|&mark| trimmed.starts_with(mark))
        {
            in_fence = Some(fence);
        } else if let Some((markdown, title, explicit_anchor)) = parse_guide_heading_line(trimmed) {
            if index > 0 {
                sections.push(current);
            }
            let base = explicit_anchor.unwrap_or_else(|| guide_heading_anchor_slug(&title));
            let anchor = (!base.is_empty()).then(|| {
                let count = seen_slugs.entry(base.clone()).or_default();
                *count += 1;
                if *count == 1 {
                    base
                } else {
                    format!("{base}-{}", *count - 1)
                }
            });
            current = MarkdownSection { anchor, markdown };
            continue;
        }
        if index > 0 {
            current.markdown.push('\n');
        }
        current.markdown.push_str(line);
    }
    sections.push(current);
    sections
}

#[derive(IntoElement)]
struct HelpGuideSurface {
    parent: Entity<WorkspaceWindow>,
}

impl RenderOnce for HelpGuideSurface {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let win_id = self.parent.read(cx).window_id.clone();
        HelpUiGlobal::bind_window_close(&win_id, window, cx);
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
        cx.try_global::<HelpUiGlobal>()
            .and_then(|g| g.inner.windows.get(&self.window_id))
            .and_then(|st| st.active_anchor.clone())
    }

    pub fn help_scroll_offset(&self, cx: &App) -> Point<Pixels> {
        cx.try_global::<HelpUiGlobal>()
            .and_then(|g| g.inner.windows.get(&self.window_id))
            .map(|st| st.scroll_handle.offset())
            .unwrap_or_default()
    }

    pub fn open_help_guide(
        &mut self,
        key: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_help_guide_at(key, None, window, cx);
    }

    pub fn open_help_guide_at(
        &mut self,
        key: Option<&str>,
        anchor: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        HelpUiGlobal::bind_window_close(&self.window_id, window, cx);
        let record_history = self.help_open || !self.help_back_stack.is_empty();
        self.help_open = true;
        if key.is_some() || anchor.is_some() {
            let target = match key {
                Some(key) => self
                    .help_catalog
                    .resolve_page_key(key)
                    .map_or(key, |page| page.key.as_str()),
                None => self.help_active_key.as_str(),
            }
            .to_owned();
            self.navigate_help_page_anchor_inner(&target, anchor, record_history, cx);
        }
        window.focus(&self.help_search_input.focus_handle(cx), cx);
        cx.notify();
    }

    pub fn close_help_guide(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.help_open = false;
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
        self.help_search_input.update(cx, |inp, cx| {
            inp.set_value(query.to_owned(), window, cx);
        });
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
            .position(|section| section.anchor.as_deref() == Some(anchor))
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
            .and_then(|anchor| self.help_section_index(key, anchor));
        let state = HelpUiGlobal::state_mut(&self.window_id, cx);
        if self.help_active_key != key || state.active_anchor != norm_anchor {
            if record_history {
                state.back_meta.push(state.location(&self.help_active_key));
                state.forward_meta.clear();
                self.help_back_stack.push(self.help_active_key.clone());
                self.help_forward_stack.clear();
            }
            state.active_anchor = norm_anchor.clone();
            state.hovered_link = None;
            state.pending_scroll = Some(match section_ix {
                Some(index) => PendingHelpScroll::Section(index),
                None => PendingHelpScroll::Offset(Point::default()),
            });
            self.help_active_key = key.to_owned();
            self.clear_shared_external_browser_confirm(ExternalConfirmOrigin::Help, cx);
        } else if let Some(index) = section_ix {
            state.pending_scroll = Some(PendingHelpScroll::Section(index));
        }

        self.help_link_notice = match (&norm_anchor, section_ix) {
            (Some(a), None) => Some(format!(
                "Section '#{a}' was not found on this page — showing top of page."
            )),
            _ => None,
        };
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
        let (source, destination) = if forward {
            (&mut self.help_forward_stack, &mut self.help_back_stack)
        } else {
            (&mut self.help_back_stack, &mut self.help_forward_stack)
        };
        let Some(target) = source.pop() else {
            return;
        };
        destination.push(self.help_active_key.clone());
        let state = HelpUiGlobal::state_mut(&self.window_id, cx);
        let current = state.location(&self.help_active_key);
        let restored = if forward {
            state.back_meta.push(current);
            state.forward_meta.pop()
        } else {
            state.forward_meta.push(current);
            state.back_meta.pop()
        };
        let (anchor, offset) = restored
            .filter(|meta| meta.key == target)
            .map(|meta| (meta.anchor, meta.scroll_offset))
            .unwrap_or_default();
        state.pending_scroll = Some(
            if offset == Point::default()
                && let Some(anchor) = &anchor
                && let Some(index) = self.help_section_index(&target, anchor)
            {
                PendingHelpScroll::Section(index)
            } else {
                PendingHelpScroll::Offset(offset)
            },
        );
        state.active_anchor = anchor;
        state.hovered_link = None;
        self.help_active_key = target;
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
        let strict_offline = self.session.read(cx).offline_session_enforced;
        let target =
            self.help_catalog
                .resolve_link_from(&self.help_active_key, href, strict_offline);
        let copy_only = matches!(target, GuideLinkTarget::ExternalCopyOnly { .. });
        match target {
            GuideLinkTarget::InternalPage { key, anchor } => {
                self.navigate_help_page_anchor(&key, anchor, cx);
            }
            GuideLinkTarget::AppRoute { url } => {
                // Navigation & highlight ONLY — never mutates policy or grants permission!
                // Check `apply_deep_link` success BEFORE closing Help; on failure keep Help open.
                let routed = self.apply_deep_link(&url, window, cx);
                if routed {
                    self.clear_shared_external_browser_confirm(ExternalConfirmOrigin::Help, cx);
                    if !self.help_open {
                        self.help_link_notice = None;
                    }
                } else {
                    self.help_open = true;
                    self.help_link_notice = Some(format!(
                        "Could not open app route '{url}' — keeping Cloak Guide open."
                    ));
                    cx.notify();
                }
            }
            GuideLinkTarget::ExternalCopyOnly { url }
            | GuideLinkTarget::ExternalConfirm { url } => {
                let result = self.open_shared_external_browser_confirm(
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
                    result.err().map(|err| format!("Blocked link: {err}"))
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
        let active_meta = self.help_catalog.page_meta(&self.help_active_key);
        let article_md = self
            .help_catalog
            .page_markdown(&self.help_active_key)
            .unwrap_or("Page unavailable in offline bundle.");
        let sections = split_markdown_sections(article_md);
        let state = HelpUiGlobal::state_mut(&self.window_id, cx);
        let scroll_handle = state.scroll_handle.clone();
        let active_anchor = state.active_anchor.clone();
        match state.pending_scroll.take() {
            Some(PendingHelpScroll::Offset(offset)) => scroll_handle.set_offset(offset),
            Some(PendingHelpScroll::Section(index)) => scroll_handle.scroll_to_item(index),
            None => {}
        }
        let pending_ext = self.pending_shared_external_browser(ExternalConfirmOrigin::Help, cx);
        let narrow = window.viewport_size().width < px(640.);
        let article_id = self.help_active_key.replace('/', "-");
        let total_pages = self.help_catalog.pages.len();
        let degraded_note = if self.help_catalog.degraded_manifest {
            Some("Offline guide metadata degraded — showing compiled-in recovery guide.")
        } else if self.help_catalog.degraded_index {
            Some("Search index degraded — browsing all bundled pages remains available.")
        } else {
            None
        };

        let page_button =
            |id: String, label: String, selected: bool, key: String, anchor: Option<String>| {
                let button = Button::new(id.clone())
                    .xsmall()
                    .accessibility_id(id)
                    .label(label)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.navigate_help_page_anchor(&key, anchor.clone(), cx);
                    }));
                if selected {
                    button.primary()
                } else {
                    button.ghost()
                }
            };
        let command = |id: &'static str, label: &'static str| {
            Button::new(id)
                .xsmall()
                .ghost()
                .accessibility_id(id)
                .label(label)
        };
        let nav_col = v_flex()
            .id("help-nav-column")
            .gap_2()
            .min_w_0()
            .when(narrow, |column| column.w_full().max_h(px(180.)))
            .when(!narrow, |column| {
                column.w(px(280.)).h_full().flex_shrink_0()
            })
            .child(
                h_flex()
                    .justify_between()
                    .gap_2()
                    .child(section_heading_sm(format!(
                        "Cloak Guide ({})",
                        human_plural(total_pages, "page", "pages")
                    )))
                    .child(command("help-close", "Close").on_click(
                        cx.listener(|this, _, window, cx| this.close_help_guide(window, cx)),
                    )),
            )
            .child(
                Input::new(&self.help_search_input)
                    .id("help-search-input")
                    .accessibility_id("help-search-input")
                    .cleanable(true),
            )
            .when_some(degraded_note, |el, msg| {
                el.child(
                    div()
                        .p_2()
                        .rounded_sm()
                        .border_1()
                        .border_color(cx.theme().warning)
                        .text_xs()
                        .child(msg),
                )
            })
            .child(
                v_flex()
                    .id("help-results-scroll")
                    .flex_1()
                    .min_h_0()
                    .gap_1()
                    .overflow_y_scroll()
                    .children(hits.into_iter().take(60).map(|hit| {
                        let button = page_button(
                            format!("help-page-{}", hit.key.replace('/', "-")),
                            format!("[{}] {}", hit.group, hit.title),
                            hit.key == self.help_active_key,
                            hit.key,
                            hit.matched_anchor,
                        );
                        v_flex()
                            .w_full()
                            .min_w_0()
                            .gap_0p5()
                            .child(button.w_full())
                            .when_some(
                                hit.matched_snippet.filter(|_| !query.trim().is_empty()),
                                |row, snippet| {
                                    row.child(
                                        quiet_value(snippet, cx).w_full().min_w_0().px_2().pb_1(),
                                    )
                                },
                            )
                    })),
            );

        let headings = active_meta
            .map(|page| page.headings.as_slice())
            .unwrap_or_default();
        let toc_buttons = headings.iter().take(12).map(|heading| {
            page_button(
                format!("help-toc-{}", heading.anchor),
                heading.title.clone(),
                active_anchor.as_ref() == Some(&heading.anchor),
                self.help_active_key.clone(),
                Some(heading.anchor.clone()),
            )
        });
        let title = active_meta.map_or_else(|| "Cloak Guide".into(), |page| page.title.clone());
        let history_button = |forward| {
            let (id, label, stack) = if forward {
                ("help-forward", "Forward", &self.help_forward_stack)
            } else {
                ("help-back", "Back", &self.help_back_stack)
            };
            command(id, label)
                .disabled(stack.is_empty())
                .on_click(cx.listener(move |this, _, _, cx| this.step_help_history(forward, cx)))
        };
        let hovered_link = cx
            .try_global::<HelpUiGlobal>()
            .and_then(|g| g.inner.windows.get(&self.window_id))
            .and_then(|s| s.hovered_link.clone());
        let article_col = v_flex()
            .id("help-article-column")
            .flex_1()
            .min_w_0()
            .min_h_0()
            .h_full()
            .gap_2()
            .child(
                h_flex()
                    .flex_shrink_0()
                    .gap_2()
                    .justify_between()
                    .flex_wrap()
                    .pb_2()
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .child(
                        h_flex()
                            .gap_1()
                            .flex_wrap()
                            .min_w_0()
                            .child(history_button(false))
                            .child(history_button(true))
                            .child(section_heading_sm(title)),
                    )
                    .child(quiet_value("Bundled offline · Zero network", cx)),
            )
            .when(headings.len() > 1, |el| {
                el.child(
                    h_flex()
                        .id("help-section-jumps")
                        .w_full()
                        .min_w_0()
                        .flex_shrink_0()
                        .gap_1()
                        .flex_wrap()
                        .children(toc_buttons),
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
                el.child(
                    h_flex()
                        .id("help-link-notice")
                        .w_full()
                        .min_w_0()
                        .flex_shrink_0()
                        .p_2()
                        .gap_2()
                        .justify_between()
                        .rounded_sm()
                        .border_1()
                        .border_color(cx.theme().border)
                        .bg(cx.theme().secondary)
                        .child(div().flex_1().min_w_0().text_xs().child(note))
                        .child(
                            command("help-notice-dismiss", "Dismiss").on_click(cx.listener(
                                |this, _, _, cx| {
                                    this.help_link_notice = None;
                                    cx.notify();
                                },
                            )),
                        ),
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
                        let is_target = active_anchor.is_some()
                            && sec.anchor.as_deref() == active_anchor.as_deref();
                        let weak_click = cx.weak_entity();
                        let weak_hover = cx.weak_entity();
                        let md_id = format!("help-article-sec-{article_id}-{ix}");
                        div()
                            .id(("help-section-wrap", ix))
                            .w_full()
                            .min_w_0()
                            .when(is_target, |el| {
                                el.pl_2()
                                    .border_l_2()
                                    .border_color(cx.theme().primary)
                                    .rounded_sm()
                            })
                            .child(
                                TextView::markdown(md_id, sec.markdown)
                                    .selectable(true)
                                    .on_link_hover(move |href, _window, cx| {
                                        let next = href.cloned();
                                        let _ = weak_hover.update(cx, |this, cx| {
                                            let st = HelpUiGlobal::state_mut(&this.window_id, cx);
                                            if st.hovered_link != next {
                                                st.hovered_link = next;
                                                cx.notify();
                                            }
                                        });
                                    })
                                    .on_link_click(move |href, _ev, window, cx| {
                                        let _ = weak_click.update(cx, |this, cx| {
                                            this.handle_help_link_click(href, window, cx);
                                        });
                                    }),
                            )
                    })),
            )
            .when_some(hovered_link, |el, href| {
                let badge = if href.starts_with('#') {
                    "Section"
                } else if href.starts_with("cloak://") {
                    "App route"
                } else if href.starts_with("http://") || href.starts_with("https://") {
                    "External · confirms before opening"
                } else {
                    "Offline guide"
                };
                el.child(link_hover_bar("help-link-hover-preview", badge, &href, cx))
            });

        let container = if narrow { v_flex() } else { h_flex() };
        container
            .id("cloak-offline-help-surface")
            .size_full()
            .min_w_0()
            .p_3()
            .gap_3()
            .child(nav_col)
            .child(article_col)
    }
}
