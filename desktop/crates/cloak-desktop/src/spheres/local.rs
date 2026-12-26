//! Unified 7-Pillar / 17-Page Schema-Driven Local Workspace (`CloakSphere::Local`).

mod archive_v2;
mod archive_v2_ops;
mod benchmarks;
mod break_ui;
mod catalog;
mod content_tools;
mod engines;
mod knowledge_rollback;
mod library;
mod local_access;
mod memory;
mod model_download;
mod models_swarm;
mod models_swarm_tools;
mod notebooks;
mod profile_security;
mod quill;
mod quill_assist;
mod quill_markets;
mod quill_replay;
mod quill_watches;
mod recipes;
mod registry;
mod skycloak;
mod state;
mod voice;
mod websites;

pub(crate) use break_ui::WORST_LONG_NAME;
pub(crate) use catalog::{build_local_model_catalog, detect_host_hardware};
pub(crate) use content_tools::reject_windows_reparse_points;
pub(crate) use model_download::ActiveModelDownload;
pub(crate) use models_swarm::{
    model_download_details, model_requirements, render_active_download_progress,
};
pub(crate) use notebooks::{notebook_trust_label, runtime_kind_label};
pub(crate) use registry::{
    blocked_download_reason, direct_downloads_allowed, render_inline_mode_switch_bar,
    render_virtual_rows, render_wrapped_url_row,
};
pub(crate) use state::{CaptureReview, LocalUiState, ensure_local_inputs, local_ui_entity};

use crate::shared_shell::LayoutTier;
use crate::spheres::local::registry::{
    LOCAL_PILLARS, LocalPage, LocalPillar, page_spec, pillar_spec, resolve_page_from_route_alias,
};
use crate::spheres::local::state::StudioToolTab;
use crate::state::LocalSubTab;
use crate::workspace::WorkspaceWindow;
use cloak_platform::chrome::{CloakDestination, LocalSubRoute};
use cloak_preferences::PreferenceStatus;
use cloak_ui_kit::{
    BreakUiMode, Btn, Format, NoticeTone, PostureBanner, SHOW_BREAK_UI, SectionTabs, UiSurface,
    WindowStore,
};
use gpui_kit::component::{ActiveTheme as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
cloak_ui_kit::impl_window_store_global!(LocalDefaultPageInitGlobal, bool);

pub(crate) fn stop_imports(cx: &mut App) -> Vec<smol::channel::Receiver<()>> {
    let Some(g) = cx.try_global::<state::LocalWorkspaceGlobal>() else {
        return Vec::new();
    };
    let windows = g.windows.values().cloned().collect::<Vec<_>>();
    let mut imports = Vec::new();
    for window in windows {
        window.update(cx, |ui, _| {
            if let state::WebsiteImportPhase::InProgress { handle } = &ui.website_import_phase {
                imports.push(handle.finished.clone());
            }
            ui.cancel_all_jobs();
        });
    }
    imports
}

fn ensure_local_default_eviction(window_id: &str, window: &mut Window, cx: &mut App) {
    cloak_ui_kit::WindowStore::ensure_eviction::<bool, LocalDefaultPageInitGlobal>(
        window_id, window, cx,
    );
}

impl WorkspaceWindow {
    pub(crate) fn current_local_destination(&self, cx: &App) -> CloakDestination {
        let page = cx
            .try_global::<state::LocalWorkspaceGlobal>()
            .and_then(|g| g.windows.get(&self.window_id))
            .map(|ent| ent.read(cx).active_page)
            .unwrap_or(LocalPage::Models);
        CloakDestination::Local {
            sub: local_sub_route_for_page(page),
        }
    }

    /// Navigates directly to a Local page while keeping `host_readonly.local_sub_tab`
    /// synchronized for deep-link / test compatibility.
    pub(crate) fn navigate_local_page(&mut self, target: LocalPage, cx: &mut Context<Self>) {
        self.apply_local_page_inner(target, true, cx);
    }

    fn apply_local_page_inner(
        &mut self,
        target: LocalPage,
        record_history: bool,
        cx: &mut Context<Self>,
    ) {
        let coarse = coarse_sub_tab_for_page(target);
        if coarse == LocalSubTab::ModelsAndPacks {
            self.refresh_host_readonly_store(cx);
        }
        self.host_readonly.update(cx, |h, cx| {
            h.local_sub_tab = coarse;
            cx.notify();
        });
        let (prev_page, kick_pqc, scan_models) =
            local_ui_entity(&self.window_id, cx).update(cx, |s, cx| {
                let prev = s.active_page;
                s.active_page = target;
                s.last_synced_sub_tab = coarse;
                if prev == LocalPage::Engines && target != LocalPage::Engines {
                    s.engines.cancel_server_scan();
                }
                cx.notify();
                (
                    prev,
                    target == LocalPage::SecretsBroker
                        && s.pqc_audit_report.is_none()
                        && !s.pqc_audit_running,
                    needs_model_disk_scan(target),
                )
            });
        if record_history
            && prev_page != target
            && self.active_sphere == crate::state::CloakSphere::Local
        {
            self.record_sub_navigation(
                CloakDestination::Local {
                    sub: local_sub_route_for_page(prev_page),
                },
                CloakDestination::Local {
                    sub: local_sub_route_for_page(target),
                },
                cx,
            );
        }
        if kick_pqc {
            self.trigger_offline_pqc_audit(cx);
        }
        if scan_models {
            self.refresh_local_models_disk_status(cx);
        }
        if target == LocalPage::LocalAccess {
            self.refresh_local_access_snapshot(true, cx);
        }
        if target != prev_page || self.active_sphere != crate::state::CloakSphere::Local {
            self.refresh_local_tools(target, cx);
        }
        cx.notify();
    }

    pub fn apply_local_sub_route(&mut self, sub: Option<&str>, cx: &mut Context<Self>) {
        if let Some(page) = sub.and_then(resolve_page_from_route_alias) {
            self.apply_local_page_inner(page, false, cx);
        }
    }

    pub(crate) fn sync_local_from_router(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(CloakDestination::Local { sub }) =
            crate::shared_shell::consume_destination_for_window(&self.window_id, cx, |d| {
                matches!(d, CloakDestination::Local { .. })
            })
        else {
            return false;
        };
        let target = resolve_page_from_route_alias(sub.canonical_slug())
            .unwrap_or_else(|| local_page_for_sub_route(sub));
        self.apply_local_page_inner(target, false, cx);
        true
    }

    pub(crate) fn set_local_status_notice(&mut self, msg: String, cx: &mut Context<Self>) {
        self.update_local_ui(cx, |s| s.status_notice = Some(msg));
    }

    /// Unified 7-Pillar / 17-Page Local sphere renderer.
    pub(crate) fn render_local_sphere_with_tabs(
        &self,
        window: &mut Window,
        pane_width: Pixels,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        self.ensure_local_session_policy_observer(cx);
        self.sync_private_inbox_from_disk(false, cx);
        let sess = self.session.read(cx).clone();
        let host_store = self.host_readonly.read(cx).clone();
        let pending_prefs = self
            .prefs
            .read(cx)
            .doc
            .items
            .iter()
            .filter(|i| i.status == PreferenceStatus::Pending)
            .count();
        let routed_page =
            crate::shared_shell::consume_destination_for_window(&self.window_id, cx, |d| {
                matches!(d, CloakDestination::Local { .. })
            })
            .and_then(|d| match d {
                CloakDestination::Local { sub } => Some(local_page_for_sub_route(sub)),
                _ => None,
            });

        let was_first_visit = !self.service.is_fixture_mode()
            && !cx
                .try_global::<LocalDefaultPageInitGlobal>()
                .is_some_and(|g| g.inner.read_for(&self.window_id));
        if was_first_visit {
            *cx.default_global::<LocalDefaultPageInitGlobal>()
                .inner
                .entry_mut(&self.window_id) = true;
        }
        let first_open_default_models = was_first_visit && routed_page.is_none();

        let (
            active_page,
            notice,
            preview_320,
            show_spec,
            inbox_n,
            aborted_model,
            scan_models_now,
            page_changed,
        ) = local_ui_entity(&self.window_id, cx).update(cx, |st, _| {
            let aborted = st.enforce_policy_teardown(
                sess.policy_epoch,
                sess.security_profile,
                sess.offline_session_enforced,
            );
            let prev_page = st.active_page;
            let mut scan_models = false;
            if let Some(page) = routed_page {
                st.active_page = page;
                st.last_synced_sub_tab = coarse_sub_tab_for_page(page);
                scan_models = needs_model_disk_scan(page);
            } else if first_open_default_models && st.active_page == LocalPage::AiProfile {
                st.active_page = LocalPage::Models;
                st.last_synced_sub_tab = host_store.local_sub_tab;
                scan_models = true;
            } else if host_store.local_sub_tab != st.last_synced_sub_tab {
                st.active_page = match host_store.local_sub_tab {
                    LocalSubTab::AiProfile => LocalPage::AiProfile,
                    LocalSubTab::MemoryAndProjects => LocalPage::MemoryProjects,
                    LocalSubTab::ModelsAndPacks => LocalPage::Models,
                };
                st.last_synced_sub_tab = host_store.local_sub_tab;
                scan_models = needs_model_disk_scan(st.active_page);
            }
            if prev_page == LocalPage::Engines && st.active_page != LocalPage::Engines {
                st.engines.cancel_server_scan();
            }
            if host_store.last_deep_link != st.last_synced_deep_link {
                st.last_synced_deep_link = host_store.last_deep_link.clone();
            }
            let inbox_n = st
                .inbox_items
                .iter()
                .filter(|i| i.status == "Inbox")
                .count();
            (
                st.active_page,
                st.status_notice.clone(),
                st.narrow_320_preview,
                st.show_agent_details,
                inbox_n,
                aborted,
                scan_models,
                st.active_page != prev_page,
            )
        });
        if scan_models_now {
            self.refresh_local_models_disk_status(cx);
        }
        if page_changed {
            self.refresh_local_tools(active_page, cx);
        }
        if let Some((spec, models_dir)) = aborted_model {
            self.inspect_aborted_model_on_disk_async(spec, models_dir, cx);
        }
        let show_spec = !sess.locked && (show_spec || self.settings_show_agent_tooltips(cx));

        let active_spec = page_spec(active_page);
        let active_pillar = pillar_spec(active_spec.pillar);
        let attention = pending_prefs + inbox_n;
        let bar = |id: &'static str, pad, cx: &App| {
            h_flex()
                .id(id)
                .w_full()
                .min_w_0()
                .flex_shrink_0()
                .px(px(16.))
                .py(px(pad))
                .border_b_1()
                .border_color(cx.theme().border)
        };
        let width = if preview_320 {
            pane_width.min(px(320.))
        } else {
            pane_width
        };
        let narrow_320 = LayoutTier::from_viewport(width, window.rem_size()).is_compact();
        let has_subpages = active_pillar.pages.len() > 1;
        let guide = || {
            active_spec.value_card().map(|card| {
                if narrow_320 {
                    card.info_button()
                } else {
                    card.guide(cx)
                }
            })
        };
        let reserved = if narrow_320 { px(40.) } else { px(222.) };
        let tabs = LOCAL_PILLARS.iter().map(|pillar| {
            let label = if pillar.id == LocalPillar::InboxProfile && attention > 0 {
                format!("{} ({attention})", pillar.label).into()
            } else {
                pillar.label.into()
            };
            (pillar.id, pillar.element_id, label, Some(pillar.icon))
        });
        let sections = SectionTabs::segmented(
            tabs,
            Some(active_pillar.id),
            width - px(32.) - if has_subpages { px(0.) } else { reserved },
            window,
            cx,
            cx.listener(|this, pillar: &LocalPillar, window, cx| {
                window.focus(&this.window_focus, cx);
                this.navigate_local_page(pillar_spec(*pillar).default_page, cx);
            }),
        );

        let win_hook_id = self.window_id.clone();

        v_flex()
            .id("local-sphere-root")
            .size_full()
            .when(preview_320, |el| {
                el.w(width).border_r_1().border_color(cx.theme().border)
            })
            .min_w_0()
            .child(WindowStore::mount_hook(move |window, cx| {
                ensure_local_default_eviction(&win_hook_id, window, cx);
            }))
            .child(
                bar("local-pillar-bar", 8., cx)
                    .child(sections)
                    .when(!has_subpages, |bar| {
                        bar.children(guide().map(|b| b.ml_auto()))
                    }),
            )
            .when(has_subpages, |el| {
                let pages = active_pillar.pages.iter().map(|pg| {
                    let spec = page_spec(*pg);
                    (*pg, spec.element_id, spec.title.into(), None)
                });
                el.child(
                    bar("local-subpage-bar", 7., cx)
                        .gap_2()
                        .child(SectionTabs::segmented(
                            pages,
                            Some(active_page),
                            width - px(32.) - reserved,
                            window,
                            cx,
                            cx.listener(|this, page: &LocalPage, window, cx| {
                                window.focus(&this.window_focus, cx);
                                this.navigate_local_page(*page, cx)
                            }),
                        ))
                        .children(guide().map(|b| {
                            if matches!(
                                active_page,
                                LocalPage::Models
                                    | LocalPage::Benchmarks
                                    | LocalPage::Voice
                                    | LocalPage::Media
                            ) {
                                b.ml_auto()
                            } else {
                                b
                            }
                        })),
                )
            })
            .when(show_spec, |el| {
                let spec_md = format!(
                    "{}\n{}",
                    active_spec.subtitle,
                    active_spec.agent_details.markdown_summary()
                );
                el.child(
                    v_flex()
                        .px_3()
                        .pt_2()
                        .gap_1()
                        .child(active_spec.agent_details.strip(move |_, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(spec_md.clone()))
                        })),
                )
            })
            .when_some(notice, |el, msg| {
                el.child(
                    h_flex()
                        .px_3()
                        .pt_2()
                        .gap_2()
                        .items_start()
                        .child(
                            div().flex_1().min_w_0().child(
                                PostureBanner::new(NoticeTone::Neutral, "Local Status")
                                    .maybe_body(Some(msg.into()))
                                    .render(cx),
                            ),
                        )
                        .child(Btn::v_ghost(
                            "local-status-dismiss",
                            "Dismiss",
                            |t, cx| t.update_local_ui(cx, |s| s.status_notice = None),
                            cx,
                        )),
                )
            })
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .overflow_hidden()
                    .child(self.render_local_active_page(active_page, narrow_320, window, cx)),
            )
    }

    fn render_local_active_page(
        &self,
        page: LocalPage,
        narrow_320: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match page {
            LocalPage::Models => self
                .render_local_models_page(narrow_320, cx)
                .into_any_element(),
            LocalPage::Engines => UiSurface::scroll_pane("local-engines-page")
                .child(self.render_local_engines_panel(cx))
                .into_any_element(),
            LocalPage::Studio => self.render_local_studio(cx).into_any_element(),
            LocalPage::Benchmarks => self
                .render_local_benchmarks_page(narrow_320, cx)
                .into_any_element(),
            LocalPage::Swarm => self
                .render_local_swarm_page(narrow_320, cx)
                .into_any_element(),
            LocalPage::Library => self
                .render_local_library_page(narrow_320, cx)
                .into_any_element(),
            LocalPage::Websites => self
                .render_local_websites_page(narrow_320, cx)
                .into_any_element(),
            LocalPage::Notebooks => self.render_local_notebooks_page(cx).into_any_element(),
            LocalPage::Recipes => self.render_local_recipes_page(cx).into_any_element(),
            LocalPage::Voice => self
                .render_local_voice_page(narrow_320, cx)
                .into_any_element(),
            LocalPage::Media => self
                .render_local_media_page(narrow_320, cx)
                .into_any_element(),
            LocalPage::Inbox => self
                .render_local_inbox_page(narrow_320, cx)
                .into_any_element(),
            LocalPage::AiProfile => self
                .render_local_ai_profile_sphere(narrow_320, cx)
                .into_any_element(),
            LocalPage::MemoryProjects => self
                .render_local_memory_and_projects(narrow_320, window, cx)
                .into_any_element(),
            LocalPage::SecretsBroker => self
                .render_local_secrets_page(narrow_320, window, cx)
                .into_any_element(),
            LocalPage::Datasets => self
                .render_local_datasets_page(narrow_320, cx)
                .into_any_element(),
            LocalPage::Archive => self
                .render_local_archive_page(window, cx)
                .into_any_element(),
            LocalPage::LocalAccess => self.render_local_access_page(cx).into_any_element(),
            LocalPage::Overview => self.render_local_overview_page(cx).into_any_element(),
        }
    }

    pub(crate) fn invalidate_local_notebooks(&self, cx: &mut App) -> bool {
        let Some(ui) = cx
            .try_global::<state::LocalWorkspaceGlobal>()
            .and_then(|g| g.windows.get(&self.window_id).cloned())
        else {
            return false;
        };
        ui.update(cx, |s, cx| {
            s.invalidate_notebook_library();
            cx.notify();
            s.active_page == LocalPage::Notebooks
        })
    }

    pub(crate) fn notify_local_notebooks_science_updated(&self, cx: &mut Context<Self>) {
        if self.invalidate_local_notebooks(cx)
            && self.active_sphere == crate::state::CloakSphere::Local
            && !self.help_open
        {
            self.sync_notebooks_readonly(false, cx);
        }
    }

    pub(crate) fn on_local_break_ui_mode_changed(
        &mut self,
        prev: BreakUiMode,
        next: BreakUiMode,
        cx: &mut Context<Self>,
    ) {
        let Some(ent) = cx
            .try_global::<state::LocalWorkspaceGlobal>()
            .and_then(|g| g.windows.get(&self.window_id).cloned())
        else {
            return;
        };
        let page = ent.update(cx, |s, cx| {
            s.clear_quill();
            if next != BreakUiMode::Normal {
                s.engines.on_enter_break_ui();
                s.invalidate_notebook_library();
            }
            cx.notify();
            s.active_page
        });
        if prev != BreakUiMode::Normal && next == BreakUiMode::Normal {
            if page == LocalPage::LocalAccess {
                self.refresh_local_access_snapshot(true, cx);
            }
            self.refresh_local_tools(page, cx);
        }
    }

    pub(crate) fn refresh_local_access_if_active(&self, cx: &mut Context<Self>) {
        if self.active_sphere != crate::state::CloakSphere::Local {
            return;
        }
        let is_local_access = cx
            .try_global::<state::LocalWorkspaceGlobal>()
            .and_then(|g| g.windows.get(&self.window_id))
            .is_some_and(|ent| ent.read(cx).active_page == LocalPage::LocalAccess);
        if is_local_access {
            self.refresh_local_access_snapshot(true, cx);
        }
    }

    fn refresh_local_tools(&self, page: LocalPage, cx: &mut Context<Self>) {
        match page {
            LocalPage::Engines => self.maybe_auto_refresh_local_engines(cx),
            LocalPage::Studio
                if local_ui_entity(&self.window_id, cx).read(cx).studio_tab
                    == StudioToolTab::LoraSpeculative =>
            {
                self.maybe_probe_lora_studio(cx);
            }
            _ => {}
        }
    }

    pub(crate) fn render_local_dev_toggles(&self, cx: &mut Context<Self>) -> AnyElement {
        let (show_spec, narrow_320) = cx
            .try_global::<state::LocalWorkspaceGlobal>()
            .and_then(|g| g.windows.get(&self.window_id))
            .map_or((false, false), |ent| {
                let s = ent.read(cx);
                (s.show_agent_details, s.narrow_320_preview)
            });
        h_flex()
            .gap_1()
            .child(Btn::v_toggle(
                "local-break-ui-agent-spec",
                Format::pick(show_spec, "Agent Spec: ON", "Agent Spec"),
                show_spec,
                |t, cx| t.update_local_ui(cx, |s| s.show_agent_details = !s.show_agent_details),
                cx,
            ))
            .child(Btn::v_toggle(
                "local-break-ui-320px",
                Format::pick(narrow_320, "320px: ON", "320px pane"),
                narrow_320,
                |t, cx| t.update_local_ui(cx, |s| s.narrow_320_preview = !s.narrow_320_preview),
                cx,
            ))
            .into_any_element()
    }
}

const fn needs_model_disk_scan(page: LocalPage) -> bool {
    matches!(
        page,
        LocalPage::Models | LocalPage::Engines | LocalPage::Studio | LocalPage::Overview
    )
}

fn coarse_sub_tab_for_page(target: LocalPage) -> LocalSubTab {
    match target {
        LocalPage::AiProfile | LocalPage::Inbox => LocalSubTab::AiProfile,
        LocalPage::MemoryProjects => LocalSubTab::MemoryAndProjects,
        _ => LocalSubTab::ModelsAndPacks,
    }
}

const fn local_sub_route_for_page(page: LocalPage) -> LocalSubRoute {
    match page {
        LocalPage::Overview => LocalSubRoute::Overview,
        LocalPage::Models => LocalSubRoute::Models,
        LocalPage::Engines => LocalSubRoute::Engines,
        LocalPage::Studio => LocalSubRoute::Studio,
        LocalPage::Benchmarks => LocalSubRoute::Benchmarks,
        LocalPage::Swarm => LocalSubRoute::Swarm,
        LocalPage::Library => LocalSubRoute::Files,
        LocalPage::Websites => LocalSubRoute::Websites,
        LocalPage::Notebooks => LocalSubRoute::Notebooks,
        LocalPage::Recipes => LocalSubRoute::Recipes,
        LocalPage::Voice => LocalSubRoute::Voice,
        LocalPage::Media => LocalSubRoute::Media,
        LocalPage::Inbox => LocalSubRoute::Inbox,
        LocalPage::AiProfile => LocalSubRoute::AiProfile,
        LocalPage::MemoryProjects => LocalSubRoute::MemoryProjects,
        LocalPage::SecretsBroker => LocalSubRoute::SecretsBroker,
        LocalPage::Datasets => LocalSubRoute::OfflinePacks,
        LocalPage::Archive => LocalSubRoute::Archive,
        LocalPage::LocalAccess => LocalSubRoute::LocalAccess,
    }
}

const fn local_page_for_sub_route(sub: LocalSubRoute) -> LocalPage {
    match sub {
        LocalSubRoute::Overview => LocalPage::Overview,
        LocalSubRoute::Models => LocalPage::Models,
        LocalSubRoute::Engines => LocalPage::Engines,
        LocalSubRoute::Studio => LocalPage::Studio,
        LocalSubRoute::Benchmarks => LocalPage::Benchmarks,
        LocalSubRoute::Swarm => LocalPage::Swarm,
        LocalSubRoute::Files => LocalPage::Library,
        LocalSubRoute::Websites => LocalPage::Websites,
        LocalSubRoute::Notebooks => LocalPage::Notebooks,
        LocalSubRoute::Recipes => LocalPage::Recipes,
        LocalSubRoute::Voice => LocalPage::Voice,
        LocalSubRoute::Media => {
            if SHOW_BREAK_UI {
                LocalPage::Media
            } else {
                LocalPage::Voice
            }
        }
        LocalSubRoute::Inbox => LocalPage::Inbox,
        LocalSubRoute::AiProfile => LocalPage::AiProfile,
        LocalSubRoute::MemoryProjects => LocalPage::MemoryProjects,
        LocalSubRoute::SecretsBroker => LocalPage::SecretsBroker,
        LocalSubRoute::Skycloak => LocalPage::Overview, // Legacy links are redirected by the router.
        LocalSubRoute::OfflinePacks => LocalPage::Datasets,
        LocalSubRoute::Archive => LocalPage::Archive,
        LocalSubRoute::LocalAccess => LocalPage::LocalAccess,
    }
}
