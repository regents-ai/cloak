use super::*;

impl WorkspaceWindow {
    pub(super) fn render_model_row_card(
        m: &LocalModelEntry,
        (host_ram_gib, free, is_best_fit, is_selected): (u32, Option<u64>, bool, bool),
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
        let disk_fit = m.disk_free_label(free);
        let disk_shortfall = m.disk_shortfall(free).unwrap_or(0);
        let row_active =
            active_download.filter(|a| a.matches_model(&m.id, m.pinned_catalog_id.as_deref()));
        let can_select = m.installed && m.chat_runnable && !m.is_external_decision;
        let mut meta = model_requirements(m);
        if m.context_tokens > 0 {
            meta.push_str(&format!(
                " · {} ctx",
                Format::thousands(m.context_tokens as u64)
            ));
        }
        let opt_in_tag = m
            .opt_in_large
            .then(|| format!("{} GB+ Opt-in", m.min_ram_gib.max(64)));
        let highlight = is_best_fit
            .then_some("Best fit")
            .or(m.highlight_tag.as_deref())
            .filter(|tag| !m.is_external_decision || !tag.contains("Decision"));
        for tag in [
            Some(m.memory_fit_label(host_ram_gib)),
            disk_fit.as_deref(),
            m.supports_vision.then_some("Vision"),
            m.supports_tools.then_some("Tools"),
            opt_in_tag.as_deref().filter(|tag| Some(*tag) != highlight),
            m.is_external_decision.then_some("Decision · /v1/systemone"),
            (m.supports_unfiltered_lora && m.category != ModelCategoryTab::UncensoredAbliterated)
                .then_some("Optional Unfiltered LoRA"),
            highlight,
        ]
        .into_iter()
        .flatten()
        {
            meta.push_str(" · ");
            meta.push_str(tag);
        }

        let primary_action = if m.category == ModelCategoryTab::Scientific
            && !m.chat_runnable
            && m.pinned_catalog_id.is_none()
        {
            meta.push_str(" · For marimo notebooks in Bio & Molecule");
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
                row.child(StatusPill::label("Recommended", NoticeTone::LiveGreen, cx))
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

        UiSurface::card(format!("model-card-{}", m.id), cx)
            .p_2p5()
            .gap_1()
            .child(
                UiSurface::bar()
                    .items_start()
                    .justify_between()
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w(px(160.))
                            .gap_0p5()
                            .child(heading_row)
                            .child(UiSurface::quiet(meta, cx))
                            .when_some(rec_reason, |col, note| {
                                col.child(UiSurface::quiet(note, cx))
                            }),
                    )
                    .child(actions),
            )
            .children(model_download_details(m, row_active, cx))
            .child(UiSurface::quiet(Format::end_truncate(&m.summary, 180), cx))
            .when(
                m.category == ModelCategoryTab::UncensoredAbliterated
                    && m.pinned_catalog_id.is_none()
                    && !m.evidence.is_empty(),
                |el| el.child(UiSurface::quiet(Format::end_truncate(&m.evidence, 220), cx)),
            )
            .child(render_model_source_row(
                format!("model-url-{}", m.id),
                m,
                row_active.is_some() || (!m.installed && m.has_partials),
                cx,
            ))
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
