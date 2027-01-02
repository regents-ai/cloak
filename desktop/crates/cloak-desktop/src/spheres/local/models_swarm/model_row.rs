use super::*;
use crate::spheres::local::catalog::{HostHardwareSummary, model_matches_category};

pub(super) const MODELS_TOUR_STEPS: &[PageTourStep] = &[
    PageTourStep {
        tag: "Hardware",
        title: "1. Check your hardware readiness once at the top",
        body: concat!(
            "Your GPU backend, RAM, and free disk space appear once in the top bar. ",
            "Cloak highlights models that fit your machine and flags any that need more space.",
        ),
    },
    PageTourStep {
        tag: "Categories",
        title: "2. Pick a model category for your task",
        body: concat!(
            "Use the segmented tabs to switch between Fast Decisions, Everyday Agentic, ",
            "Smarter Slower, Scientific, and Uncensored models. Hover any tab for details.",
        ),
    },
    PageTourStep {
        tag: "Verify",
        title: "3. Hover for repo & engine details, click for SHA-256",
        body: concat!(
            "Curated downloads are revision- and SHA-256-pinned. Hover a model’s spec or repo ",
            "pill for GitHub/Hugging Face info, engine build, and license, or open Source & SHA-256.",
        ),
    },
    PageTourStep {
        tag: "Run",
        title: "4. Download, import, or run offline",
        body: concat!(
            "Download the green Recommended pick in one click, or click Import… for local ",
            "GGUF/MLX files on disk. Once installed, open Engines or Quill Chat to run offline.",
        ),
    },
];

pub(super) const fn category_accent(cat: ModelCategoryTab) -> NoticeTone {
    match cat {
        ModelCategoryTab::FastDecisions | ModelCategoryTab::Scientific => NoticeTone::LiveGreen,
        ModelCategoryTab::EverydayAgentic | ModelCategoryTab::SmarterSlower => NoticeTone::InfoBlue,
        ModelCategoryTab::UncensoredAbliterated => NoticeTone::SecurityOrange,
    }
}

pub(super) fn model_provenance_tooltip(m: &LocalModelEntry) -> SharedString {
    let files = if m.pinned_files.is_empty() {
        "Manual / external source".to_owned()
    } else {
        format!(
            "{} pinned (SHA-256 verified)",
            Format::plural(m.pinned_files.len(), "file", "files")
        )
    };
    let ctx = if m.context_tokens > 0 {
        format!(" · {} ctx", Format::thousands(m.context_tokens as u64))
    } else {
        String::new()
    };
    format!(
        "Repo: {}\nRevision: {} · License: {}\nEngine: {}{ctx}\nURL: {}\n{files}\nClick Source & SHA-256 for full hashes.",
        m.repo,
        Format::middle_truncate(&m.revision, 16),
        m.license,
        m.engine,
        m.download_url,
    )
    .into()
}

pub(super) fn model_spec_tooltip(
    m: &LocalModelEntry,
    host_ram_gib: u32,
    free: Option<u64>,
    rec_reason: Option<&str>,
) -> SharedString {
    let mut lines = vec![
        format!("Engine: {}", m.engine),
        format!(
            "Size: {:.1} GB on disk · {:.1} GB working memory (min {} GB RAM)",
            m.download_gb, m.working_memory_gb, m.min_ram_gib
        ),
        format!("Host fit: {}", m.fit_label(host_ram_gib, free)),
    ];
    if m.context_tokens > 0 {
        lines.push(format!(
            "Context window: {} tokens",
            Format::thousands(m.context_tokens as u64)
        ));
    }
    if let Some(note) = rec_reason {
        lines.push(note.to_owned());
    }
    lines.join("\n").into()
}

pub(super) struct ModelsHeroSpec<'a> {
    pub hw: &'a HostHardwareSummary,
    pub installed_count: usize,
    pub free: Option<u64>,
    pub models_dir: &'a Path,
    pub online_ok: bool,
    pub posture_label: String,
    pub posture_tone: PrivacyBadgeTone,
    pub locked: bool,
    pub break_mode: BreakUiMode,
    pub studio_busy: bool,
    pub fixture: Option<fn(&std::process::Command) -> bool>,
    pub tour_step: Option<usize>,
}

impl WorkspaceWindow {
    pub(super) fn render_models_hero_zone(
        &self,
        s: ModelsHeroSpec<'_>,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let tour_active = s.tour_step.is_some();
        let fixture = s.fixture;
        let tour_btn = PageTour::button(
            "local-models-tour-btn",
            tour_active,
            cx.listener(|this, _, _, cx| {
                this.update_local_ui(cx, |st| {
                    st.models_tour_step = if st.models_tour_step.is_some() {
                        None
                    } else {
                        Some(0)
                    };
                });
            }),
            cx,
        );
        let overrides_dis = s.locked || s.break_mode != BreakUiMode::Normal;
        let reveal_btn = Btn::of(
            "models-reveal-overrides",
            "Overrides…",
            Btn::Ghost,
            overrides_dis,
            cx.listener(move |this, _, _, cx| {
                this.spawn_model_job(
                    |st| &mut st.override_gen,
                    |st| st.override_notice = None,
                    move |svc| reveal_overrides(svc, fixture),
                    |st, text| st.override_notice = Some(text),
                    cx,
                );
            }),
        )
        .tooltip(if overrides_dis {
            "Unlock Cloak to open the local model overrides folder"
        } else {
            "Open local model overrides folder on disk"
        });
        let import_dis = s.locked || s.break_mode != BreakUiMode::Normal || s.studio_busy;
        let import_btn = Btn::with_disabled_reason(
            Btn::v_win(
                "models-import-from-disk",
                "Import…",
                Btn::active_kind(!s.online_ok),
                import_dis,
                |this, w, cx| {
                    let mlx = local_ui_entity(&this.window_id, cx)
                        .read(cx)
                        .studio_format_mlx;
                    this.navigate_local_page(LocalPage::Studio, cx);
                    this.select_models_studio_tab(StudioToolTab::StudioInspector, cx);
                    this.prompt_and_inspect_local_model(mlx, w, cx);
                },
                cx,
            )
            .tooltip("Import a local GGUF or MLX model from disk"),
            import_dis,
            Some(if s.locked {
                "Unlock Cloak first"
            } else if s.studio_busy {
                "Model Studio is busy inspecting or importing"
            } else {
                "Unavailable in preview mode"
            }),
        );
        let right_actions = UiSurface::row_wrap()
            .gap_1p5()
            .child(tour_btn)
            .child(reveal_btn)
            .child(import_btn);

        let disk_val = s.free.map_or_else(
            || "Unknown".to_owned(),
            |b| format!("{:.1} GB free", b as f64 / 1e9),
        );
        let disk_tone = match s.free {
            Some(b) if b < 15_000_000_000 => NoticeTone::SecurityOrange,
            Some(_) => NoticeTone::LiveGreen,
            None => NoticeTone::Neutral,
        };
        let hw_chips = UiSurface::row_wrap()
            .gap_1p5()
            .child(UiSurface::hover_chip(
                "models-hw-backend",
                format!("{} · {}", s.hw.gpu_backend, s.hw.os_label),
                Some(LucideIcon::Cpu),
                NoticeTone::InfoBlue,
                Some(
                    format!(
                        "Local accelerator backend: {} on {}",
                        s.hw.gpu_backend, s.hw.os_label
                    )
                    .into(),
                ),
                cx,
            ))
            .child(UiSurface::hover_chip(
                "models-hw-ram",
                format!("{} GB RAM", s.hw.ram_gib),
                None,
                NoticeTone::Neutral,
                Some("Detected system/unified memory used to match recommended models.".into()),
                cx,
            ))
            .child(UiSurface::hover_chip(
                "models-hw-disk",
                disk_val,
                Some(LucideIcon::HardDrive),
                disk_tone,
                Some(format!("Available disk space in {}", s.models_dir.display()).into()),
                cx,
            ))
            .child(UiSurface::hover_chip(
                "models-hw-installed",
                format!(
                    "{} installed",
                    Format::plural(s.installed_count, "model", "models")
                ),
                None,
                if s.installed_count > 0 {
                    NoticeTone::LiveGreen
                } else {
                    NoticeTone::Neutral
                },
                Some("Downloaded or imported models ready to run offline.".into()),
                cx,
            ));

        let header = PageHeader::new("Models")
            .posture(s.posture_label, s.posture_tone)
            .right(right_actions)
            .render(cx);

        UiSurface::zone_card(
            "local-models-hero",
            Some(NoticeTone::InfoBlue),
            matches!(s.tour_step, Some(0 | 3)),
            cx,
        )
        .child(header)
        .child(UiSurface::divider(cx))
        .child(hw_chips)
    }

    pub(super) fn render_models_tour_banner(
        &self,
        tour_step: Option<usize>,
        locked: bool,
        cx: &Context<Self>,
    ) -> Option<Stateful<Div>> {
        let step = tour_step.filter(|_| !locked)?;
        let extra = (step + 1 >= MODELS_TOUR_STEPS.len()).then(|| {
            Btn::v_win_act(
                "local-models-full-tour",
                "Full App Tour",
                Btn::Ghost,
                |this, w, cx| {
                    this.update_local_ui(cx, |s| s.models_tour_step = None);
                    this.replay_onboarding_and_tour(w, cx);
                },
                cx,
            )
            .into_any_element()
        });
        Some(PageTour::strip(
            "local-models-tour",
            MODELS_TOUR_STEPS,
            step,
            |this, next, cx| this.update_local_ui(cx, |s| s.models_tour_step = Some(next)),
            |this, cx| this.update_local_ui(cx, |s| s.models_tour_step = None),
            extra,
            cx,
        ))
    }

    pub(super) fn render_models_category_zone(
        &self,
        all_models: &[LocalModelEntry],
        active_cat: ModelCategoryTab,
        (shown_count, fit_count, ram_gib): (usize, usize, u32),
        tour_step: Option<usize>,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let accent = category_accent(active_cat);
        let cat_bar = UiSurface::segmented_bar(cx)
            .id("local-models-category-tabs")
            .children(ModelCategoryTab::ALL.iter().copied().map(|cat| {
                let n = all_models
                    .iter()
                    .filter(|m| model_matches_category(m, cat))
                    .count();
                Btn::segment(
                    cat.id(),
                    format!("{} ({})", cat.label(), Format::thousands(n as u64)),
                    cat == active_cat,
                    false,
                    cx.listener(move |t, _, _, cx| {
                        t.update_local_ui(cx, |s| s.model_category = cat)
                    }),
                    cx,
                )
                .tooltip(cat.subtitle())
            }));
        let summary_row = UiSurface::bar()
            .justify_between()
            .child(
                h_flex()
                    .flex_1()
                    .min_w(px(160.))
                    .items_center()
                    .gap_2()
                    .child(StatusPill::dot(accent, 7.0, cx))
                    .child(UiSurface::quiet(active_cat.subtitle(), cx)),
            )
            .child(UiSurface::hover_chip(
                "local-models-cat-count",
                format!("{fit_count} of {shown_count} fit RAM"),
                None,
                accent,
                Some(
                    format!(
                        "Models in {} fitting your {ram_gib} GB RAM.",
                        active_cat.label()
                    )
                    .into(),
                ),
                cx,
            ));

        UiSurface::zone_card(
            "local-models-category-zone",
            Some(accent),
            tour_step == Some(1),
            cx,
        )
        .child(cat_bar)
        .child(UiSurface::divider(cx))
        .child(summary_row)
    }

    pub(super) fn render_model_row_card(
        m: &LocalModelEntry,
        (host_ram_gib, free, is_best_fit, is_selected, spotlight): (
            u32,
            Option<u64>,
            bool,
            bool,
            bool,
        ),
        active_download: Option<&ActiveDownloadView>,
        policy: (SecurityProfile, bool, bool),
        observed: &BTreeMap<String, cloak_core::models::InstalledModelStatus>,
        models_dir: &Path,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let locked = policy.2;
        let can_delete_curated = m
            .pinned_catalog_id
            .as_deref()
            .filter(|_| !locked)
            .and_then(|pid| observed.get(pid))
            .is_some_and(|st| st.installed || st.has_partials || st.installed_bytes > 0);
        let fits = host_ram_gib >= m.min_ram_gib;
        let disk_shortfall = m.disk_shortfall(free).unwrap_or(0);
        let row_active =
            active_download.filter(|a| a.matches_model(&m.id, m.pinned_catalog_id.as_deref()));
        let can_select = m.installed && m.chat_runnable && !m.is_external_decision;

        let primary_action = if m.category == ModelCategoryTab::Scientific
            && !m.chat_runnable
            && m.pinned_catalog_id.is_none()
        {
            Btn::act(
                format!("model-open-bio-{}", m.id),
                "Open in Bio Workbench",
                Btn::Primary,
                cx.listener(|this, _, window, cx| {
                    this.navigate_with_return(
                        "Local → Models",
                        CloakDestination::Local {
                            sub: LocalSubRoute::Models,
                        },
                        CloakDestination::Work {
                            sub: WorkSubRoute::Bio,
                            item_id: None,
                        },
                        window,
                        cx,
                    );
                }),
            )
        } else {
            model_download_button(m, row_active, false, disk_shortfall, policy, cx)
        };

        let actions = UiSurface::row_wrap()
            .gap_1p5()
            .justify_end()
            .when(can_select, |bar| {
                let model_id = m.id.clone();
                let chat_id = m.pinned_catalog_id.clone().unwrap_or_else(|| m.id.clone());
                let name = m.display_name.clone();
                bar.child(Btn::of(
                    format!("model-select-{}", m.id),
                    Format::pick(is_selected, "Active", "Select"),
                    Btn::Ghost,
                    is_selected || locked,
                    cx.listener(move |this, _, _, cx| {
                        let snapshot = this.service.workspace_request_route_change_with_id(
                            "local",
                            Some(&chat_id),
                            &name,
                            false,
                        );
                        let prompt = snapshot
                            .active_thread
                            .as_deref()
                            .and_then(|t| t.route_change_prompt.clone());
                        this.update_local_ui(cx, |s| {
                            if let Some(prompt) = prompt {
                                s.status_notice = Some(prompt);
                            } else {
                                s.selected_model_id = Some(model_id.clone());
                                s.status_notice = Some(format!("Selected {name} for Local Chat."));
                            }
                        });
                    }),
                ))
            })
            .when(can_delete_curated && row_active.is_none(), |bar| {
                let (model_id, name) = (m.id.clone(), m.display_name.clone());
                bar.child(Btn::act(
                    format!("model-delete-{}", m.id),
                    Format::pick(m.installed, "Delete", "Discard"),
                    Btn::Danger,
                    cx.listener(move |this, _, _, cx| {
                        this.delete_installed_local_model(&model_id, &name, cx)
                    }),
                ))
            })
            .child(primary_action)
            .children(m.more_info("model"));

        let rec_reason = m.recommended_for_host.then(|| {
            if !m.installed && disk_shortfall > 0 {
                format!("Closest fit for your {host_ram_gib} GB RAM (needs more free disk space).")
            } else if free.is_some() {
                format!("Matched to your {host_ram_gib} GB RAM and free disk space.")
            } else {
                format!("Matched to your {host_ram_gib} GB RAM.")
            }
        });
        let heading_row = UiSurface::row_wrap()
            .gap_1p5()
            .child(UiSurface::heading_sm(m.display_name.clone()).text_color(cx.theme().foreground))
            .when(m.recommended_for_host, |row| {
                row.child(UiSurface::hover_chip(
                    format!("model-rec-{}", m.id),
                    "Recommended",
                    Some(LucideIcon::Sparkles),
                    NoticeTone::LiveGreen,
                    rec_reason.clone().map(Into::into),
                    cx,
                ))
            })
            .when(is_selected, |row| {
                row.child(StatusPill::label("Active", NoticeTone::InfoBlue, cx))
            })
            .when(!m.installed && !fits, |row| {
                row.child(StatusPill::label(
                    format!("Needs {} GB RAM", m.min_ram_gib),
                    NoticeTone::SecurityOrange,
                    cx,
                ))
            })
            .when(
                !m.installed && disk_shortfall > 0 && row_active.is_none(),
                |row| {
                    row.child(StatusPill::label(
                        LocalModelEntry::shortfall_label(disk_shortfall),
                        NoticeTone::SecurityOrange,
                        cx,
                    ))
                },
            );

        let spec_tip = model_spec_tooltip(m, host_ram_gib, free, rec_reason.as_deref());
        let highlight = is_best_fit
            .then_some("Best fit")
            .or(m.highlight_tag.as_deref())
            .filter(|tag| !m.is_external_decision || !tag.contains("Decision"));
        let mut spec_chips = UiSurface::row_wrap().gap_1().child(UiSurface::hover_chip(
            format!("model-spec-{}", m.id),
            format!(
                "{:.1} GB · {:.1} GB RAM",
                m.download_gb, m.working_memory_gb
            ),
            Some(LucideIcon::Cpu),
            NoticeTone::Neutral,
            Some(spec_tip),
            cx,
        ));
        if m.supports_vision {
            spec_chips = spec_chips.child(UiSurface::hover_chip(
                format!("model-cap-vision-{}", m.id),
                "Vision",
                Some(LucideIcon::Eye),
                NoticeTone::InfoBlue,
                Some("Supports local image and screenshot understanding.".into()),
                cx,
            ));
        }
        if m.supports_tools {
            spec_chips = spec_chips.child(UiSurface::hover_chip(
                format!("model-cap-tools-{}", m.id),
                "Tools",
                None,
                NoticeTone::LiveGreen,
                Some("Supports structured function and MCP tool calling.".into()),
                cx,
            ));
        }
        if m.supports_unfiltered_lora && m.category != ModelCategoryTab::UncensoredAbliterated {
            spec_chips = spec_chips.child(UiSurface::hover_chip(
                format!("model-cap-lora-{}", m.id),
                "Unfiltered LoRA",
                None,
                NoticeTone::SecurityOrange,
                Some("Optional pinned Unfiltered LoRA adapter available in Model Studio.".into()),
                cx,
            ));
        }
        if let Some(tag) = highlight {
            spec_chips = spec_chips.child(UiSurface::hover_chip(
                format!("model-cap-hi-{}", m.id),
                tag,
                None,
                NoticeTone::Neutral,
                Some(format!("Engine highlight: {} ({})", tag, m.engine).into()),
                cx,
            ));
        }
        if m.category == ModelCategoryTab::Scientific
            && !m.chat_runnable
            && m.pinned_catalog_id.is_none()
        {
            spec_chips = spec_chips.child(UiSurface::hover_chip(
                format!("model-cap-bio-{}", m.id),
                "Bio Notebooks",
                None,
                NoticeTone::LiveGreen,
                Some("Designed for marimo notebooks in Work → Bio & Molecule.".into()),
                cx,
            ));
        }

        let card_accent = if m.recommended_for_host {
            Some(NoticeTone::LiveGreen)
        } else if is_selected || m.installed {
            Some(NoticeTone::InfoBlue)
        } else if !fits || disk_shortfall > 0 {
            Some(NoticeTone::Neutral)
        } else {
            None
        };
        let show_url = row_active.is_some() || (!m.installed && m.has_partials);
        let source_el = render_model_source_row(format!("model-url-{}", m.id), m, show_url, cx);

        UiSurface::zone_card(format!("model-card-{}", m.id), card_accent, spotlight, cx)
            .p_3()
            .gap_2()
            .child(
                UiSurface::bar()
                    .items_start()
                    .justify_between()
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w(px(160.))
                            .gap_1()
                            .child(heading_row)
                            .child(UiSurface::quiet(Format::end_truncate(&m.summary, 160), cx)),
                    )
                    .child(actions),
            )
            .children(model_download_details(m, row_active, cx))
            .when(
                m.category == ModelCategoryTab::UncensoredAbliterated
                    && m.pinned_catalog_id.is_none()
                    && !m.evidence.is_empty(),
                |el| el.child(UiSurface::quiet(Format::end_truncate(&m.evidence, 200), cx)),
            )
            .child(UiSurface::divider(cx))
            .child(if show_url {
                UiSurface::col().gap_1p5().child(spec_chips).child(source_el)
            } else {
                UiSurface::bar()
                    .justify_between()
                    .gap_2()
                    .child(spec_chips)
                    .child(source_el)
            })
            .when(m.is_external_decision, |el| {
                let (vllm, sglang) = external_decision_launch_commands(m, models_dir);
                el.child(
                    PostureBanner::new(
                        NoticeTone::Neutral,
                        "NVIDIA Blackwell GPU · vLLM / SGLang · /v1/systemone",
                    )
                    .body(
                        "Not runnable in bundled llama.cpp or Apple Silicon vMLX. Stage weights here \
                         or run vLLM / SGLang on a Blackwell host; Cloak auto-discovers loopback \
                         /v1/systemone on ports 8000 and 30000.",
                    )
                    .render(cx),
                )
                .children(
                    [("vLLM", vllm), ("SGLang", sglang)]
                        .into_iter()
                        .map(|(runtime, cmd)| {
                            let id = format!("model-launch-{}-{runtime}", m.id);
                            h_flex()
                                .w_full()
                                .min_w_0()
                                .gap_2()
                                .child(UiSurface::selectable_mono(id.clone(), cmd.clone(), cx).flex_1())
                                .child(Btn::act(
                                    format!("copy-{id}"),
                                    "Copy",
                                    Btn::Ghost,
                                    cx.listener(move |this, _, _, cx| {
                                        cx.write_to_clipboard(ClipboardItem::new_string(cmd.clone()));
                                        this.set_local_status_notice(
                                            format!("Copied {runtime} launch command."),
                                            cx,
                                        );
                                    }),
                                ))
                        }),
                )
            })
            .when(m.opt_in_large && !fits, |el| {
                el.child(
                    PostureBanner::new(
                        NoticeTone::Neutral,
                        format!("Opt-in large model (requires >= {} GB RAM)", m.min_ram_gib),
                    )
                    .body(Format::pick(
                        m.working_memory_gb < m.download_gb,
                        "SSD-streamed Engram / large MoE model stays strictly opt-in.",
                        "Large opt-in model — verify available RAM and free disk before downloading.",
                    ))
                    .render(cx),
                )
            })
    }
}
