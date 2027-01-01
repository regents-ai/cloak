//! Docked voice and Quick Bar controls. State and cancellation stay with the workspace window.

use super::*;
use cloak_ui_kit::BrandMark;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum QuickBarPlacement {
    TopDock,
    InlineVoice,
}

pub(super) fn render_quick_bar_strip(
    win: &WorkspaceWindow,
    placement: QuickBarPlacement,
    window: &mut Window,
    cx: &mut Context<WorkspaceWindow>,
) -> (Option<Button>, AnyElement) {
    win.sync_quick_dictation(window, cx);
    let state = win.shell_overlay_state(cx).expect("quick bar state");
    let landing = !state.quick_bar.model.visible;
    let live = state.call.is_some();
    let guiding = state.call.as_ref().is_some_and(|call| call.task.is_some());
    let screen = state
        .call
        .as_ref()
        .and_then(|call| call.screen())
        .map(|s| s.message());
    let capture = state
        .call
        .as_ref()
        .map(|c| &c.mic)
        .or(state.quick_dictation.as_ref());
    let owned_gen = capture.map(DictationSession::generation);
    let listening = owned_gen.is_some();
    let level = capture.and_then(DictationSession::input_level);
    let pitch = capture.map_or(0., DictationSession::input_pitch);
    let voice = win.service.voice_snapshot();
    let stopping = matches!(
        voice.dictation_state,
        DictationState::Listening { stopping: true, generation } if owned_gen == Some(generation)
    );
    let busy = !listening && matches!(voice.dictation_state, DictationState::Listening { .. });
    let qb = state.quick_bar.clone();
    let es = qb.spanish();
    let label = |en, spanish| Format::pick(es, spanish, en);
    let (profile, offline) = win.live_posture_core(cx);
    let shell_profile = from_core_profile(profile);
    let effective_route = if landing {
        "local"
    } else {
        qb.effective_route(profile, offline)
    };
    let in_review = qb.review.is_some();
    let allowed = QuickBarModel::allowed_routes(shell_profile, offline);
    let demo = qb.sample_attached();
    let permission = if offline {
        label("Offline", "Sin conexión")
    } else if allowed.len() == 1 {
        label("Local only", "Solo local")
    } else if allowed.len() == 2 {
        label("Anonymous cloud allowed", "Nube anónima permitida")
    } else {
        label("Cloud allowed", "Nube permitida")
    };
    let routes = (!landing && !in_review && !listening).then(|| {
        let owner = cx.entity();
        let route_label = move |route: &str| match (es, route) {
            (true, "near") => "Nube",
            (true, "zkapi") => "Anón.",
            _ => quick_bar_route_label(route),
        };
        let name = route_label(effective_route);
        let tip = format!("{name} · {permission}");
        let icon = match effective_route {
            "local" if offline => LucideIcon::WifiOff,
            "local" => LucideIcon::Lock,
            "zkapi" => LucideIcon::Shield,
            _ => LucideIcon::Cloud,
        };
        if allowed.len() == 1 || demo {
            return h_flex()
                .id("quick-bar-local")
                .gap_1()
                .child(BrandMark::icon(icon, 13.))
                .child(UiSurface::quiet(name, cx))
                .aria_label(tip.clone())
                .tooltip(UiSurface::hint(tip))
                .into_any_element();
        }
        Button::new("quick-bar-route")
            .ghost()
            .label(name)
            .icon(icon)
            .accessibility_label(format!("{} · {tip}", label("Ask", "Preguntar")))
            .tooltip(tip)
            .dropdown_menu(move |menu, window, _| {
                allowed.iter().copied().fold(menu, |menu, route| {
                    let pick = window.listener_for(&owner, move |this, _, _, cx| {
                        if this.quick_bar_actions_allowed(cx) {
                            this.select_quick_bar_route(route, cx);
                        }
                    });
                    menu.item(
                        PopupMenuItem::new(route_label(route))
                            .checked(route == effective_route)
                            .on_click(pick),
                    )
                })
            })
            .into_any_element()
    });

    let animate_input = listening && !stopping && !cx.reduce_motion();
    let with_dust = |field, editor| {
        if animate_input {
            state.voice_contours.with_dust(
                field,
                &qb.model.draft,
                editor,
                (level.unwrap_or_default(), pitch),
                cx,
            )
        } else {
            field
        }
    };
    let input_el: AnyElement = match qb.input {
        _ if live => {
            let draft = &qb.model.draft;
            let field = div()
                .w_full()
                .min_w_0()
                .text_sm()
                .line_height(rems(1.38))
                .when_else(
                    draft.is_empty(),
                    |v| {
                        let prompt = screen.unwrap_or_else(|| label("Speak…", "Habla…"));
                        v.child(UiSurface::quiet(prompt, cx))
                    },
                    |v| {
                        v.child(
                            gpui_kit::base::SelectableText::new("voice-words", draft.clone())
                                .reveal_range(draft.len()..draft.len())
                                .on_reveal(move |mut b, w, _| {
                                    if animate_input {
                                        b.size.height += px(24.);
                                    }
                                    w.request_autoscroll(b);
                                }),
                        )
                    },
                );
            div()
                .relative()
                .w_full()
                .min_w_0()
                .child(
                    div()
                        .id("voice-transcript")
                        .w_full()
                        .min_w_0()
                        .rounded_lg()
                        .px_3()
                        .py_1()
                        .min_h(px(34.))
                        .max_h(px(120.))
                        .overflow_y_scroll()
                        .border_1()
                        .border_color(cx.theme().border)
                        .child(with_dust(field, None))
                        .test_support(),
                )
                .children(win.voice_ring("input", "Transcript", "voice controls", true, false, cx))
                .into_any_element()
        }
        Some(ref inp) => {
            let editor = Textarea::new(inp)
                .accessibility_id("quick-bar-input")
                .aria_label(label("Quick Bar message", "Pregunta"))
                .w_full();
            with_dust(div().w_full().min_w_0().child(editor), Some(inp)).into_any_element()
        }
        None => UiSurface::quiet("Quick Bar initializing…", cx).into_any_element(),
    };
    let preparing = state.quick_bar_prepare.is_some();
    let mut run = win.inspect_quick_bar_run(&qb, cx);
    let has_panel = run.activity_label.is_some()
        || run.answer_text.is_some()
        || run.error_text.is_some()
        || run.cancelled;
    let has_draft = !qb.model.draft.trim().is_empty()
        || qb
            .input
            .as_ref()
            .is_some_and(|i| !i.read(cx).value().trim().is_empty());

    let lang_menu = (win.service.platform_capabilities().native_dictation_helper
        && voice.live_mic_available)
        .then(|| {
            let owner = cx.entity();
            let current = qb.language.map(|lang| lang.locale);
            let title = label("Dictation language", "Idioma de dictado");
            Button::new("quick-bar-language")
                .ghost()
                .icon(LucideIcon::Languages)
                .label(
                    current
                        .and_then(|tag| tag.split_once('-'))
                        .map_or("".into(), |(code, _)| code.to_uppercase()),
                )
                .accessibility_label(title)
                .tooltip(title)
                .disabled(
                    listening
                        || preparing
                        || qb.attached_selection.is_some() && effective_route != "local",
                )
                .dropdown_menu(move |menu, window, _| {
                    std::iter::once(None)
                        .chain(SPEECH_LANGUAGES.iter().map(Some))
                        .fold(menu, |menu, language| {
                            let name = language
                                .map_or(if es { "Sistema" } else { "System" }, |lang| lang.label);
                            let selected = language.map(|lang| lang.locale) == current;
                            let pick = window.listener_for(&owner, move |this, _, w, cx| {
                                let input = ShellOverlayGlobal::mutate(&this.window_id, cx, |st| {
                                    if st.quick_dictation.is_none() && st.quick_bar.model.visible {
                                        st.quick_bar.language = language;
                                        st.quick_bar.last_status = None;
                                    }
                                    st.quick_bar.input.clone()
                                });
                                if let Some(input) = input {
                                    let spanish =
                                        language.is_some_and(|lang| lang.locale == "es-ES");
                                    let placeholder = Format::pick(
                                        spanish,
                                        "Buscar en Cloak o preguntar…",
                                        "Search Cloak or ask a question…",
                                    );
                                    input.update(cx, |s, cx| s.set_placeholder(placeholder, w, cx));
                                    w.focus(&input.read(cx).focus_handle(cx), cx);
                                }
                                cx.notify();
                            });
                            menu.item(PopupMenuItem::new(name).checked(selected).on_click(pick))
                        })
                })
        });
    let sample = (!has_draft
        && !listening
        && !preparing
        && !has_panel
        && effective_route == "local"
        && (qb.attached_selection.is_none() || demo))
        .then(|| {
            let (icon, title) = if voice.local_wav_import_available {
                (
                    LucideIcon::Play,
                    label("Play example", "Reproducir ejemplo"),
                )
            } else {
                (
                    LucideIcon::TextQuote,
                    label("Use sample question", "Usar pregunta de ejemplo"),
                )
            };
            Btn::interactive(
                "quick-bar-example",
                cx.listener(|this, _, w, cx| this.play_voice_example(w, cx)),
            )
            .small()
            .outline()
            .icon(icon)
            .label(title)
            .disabled(busy || voice.playback_state.active_turn().is_some())
        });
    let missing = effective_route == "local"
        && has_draft
        && !listening
        && !preparing
        && !win.service.workspace_chat_route_status().1;
    let selection_bar = qb.attached_selection.as_ref().map(|sel| {
        h_flex()
            .gap_2()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .id("quick-bar-quote")
                    .max_h(px(86.))
                    .overflow_y_scroll()
                    .border_l_2()
                    .border_color(cx.theme().border)
                    .pl_2()
                    .child(UiSurface::selectable_text(
                        "quick-bar-selection",
                        sel.clone(),
                        cx,
                    )),
            )
            .child(
                Btn::symbol(
                    "quick-bar-clear-selection",
                    label("Remove selection", "Quitar selección"),
                    LucideIcon::X,
                    cx.listener(|this, _, _, cx| {
                        ShellOverlayGlobal::mutate(&this.window_id, cx, |st| {
                            st.quick_bar_prepare = None;
                            st.quick_bar.attached_selection = None;
                        });
                        cx.notify();
                    }),
                )
                .disabled(listening),
            )
    });
    let source = qb
        .source
        .as_ref()
        .filter(|_| has_panel || in_review)
        .map(|quote| {
            div()
                .id("quick-bar-source")
                .max_h(px(86.))
                .overflow_y_scroll()
                .when(qb.source.as_deref() != Some(SAMPLE_CLAUSE), |q| {
                    q.child(UiSurface::quiet(label("Source", "Fuente"), cx))
                })
                .child(UiSurface::selectable_text(
                    "quick-bar-source-text",
                    quote.to_string(),
                    cx,
                ))
        });
    let speaker = state
        .call
        .as_ref()
        .and_then(conversation::VoiceCall::cue_id)
        .or_else(|| qb.speech_id());
    let speech_active = voice
        .playback_state
        .active_turn()
        .is_some_and(|id| speaker.as_deref() == Some(id));
    let speaking = speech_active
        && matches!(
            voice.playback_state,
            cloak_desktop_service::domains::voice::PlaybackState::Playing { .. }
        );
    let local = effective_route == "local";
    let title = if live {
        label("Stop voice", "Detener voz")
    } else if listening {
        label("Stop dictation", "Detener dictado")
    } else if busy {
        label("Mic in use", "Micrófono en uso")
    } else if local && win.service.local_conversation_available() {
        label("Start local voice", "Iniciar voz local")
    } else {
        label("Dictate", "Dictar")
    };
    let mut mic = (voice.live_mic_available || listening).then(|| {
        Btn::interactive(
            "quick-bar-mic",
            cx.listener(|this, _, w, cx| this.start_voice_bar(false, w, cx)),
        )
        .accessibility_label(title)
        .tooltip(title)
        .disabled(
            !listening
                && (busy
                    || preparing
                    || in_review
                    || local && run.activity_label.is_some()
                    || win.active_review.is_some()
                    || win.is_settings_recording_shortcut(cx)),
        )
    });
    let crown = if (local || listening) && !in_review {
        mic.take().map(|button| {
            voice_crown::control(
                button,
                listening.then_some(&state.voice_contours),
                level.unwrap_or_default(),
                pitch,
                speaking,
                win.voice_ring("mic", "Microphone", "voice controls", true, false, cx),
                cx,
            )
        })
    } else {
        mic = mic.map(|b| {
            b.small().ghost().icon(if listening {
                LucideIcon::Square
            } else {
                LucideIcon::Mic
            })
        });
        None
    };
    let mark = |state, prior: Option<usize>, cx: &App| {
        use TranscriptMark::*;
        let (id, hint, icon) = match state {
            Answered => (
                "voice-answered",
                label("Answered", "Respondido"),
                LucideIcon::Check,
            ),
            Interrupted => (
                "voice-interrupted",
                label("Interrupted", "Interrumpido"),
                LucideIcon::CircleStop,
            ),
            Received => (
                "voice-sent",
                label("Received by the model", "Recibido por el modelo"),
                LucideIcon::Check,
            ),
            Sending => (
                "voice-sending",
                label("Sending…", "Enviando…"),
                LucideIcon::Clock,
            ),
            Reply => (
                "voice-reply",
                label("Reply", "Respuesta"),
                LucideIcon::MessageSquare,
            ),
        };
        let id = prior.map_or_else(|| ElementId::from(id), |i| ElementId::from((id, i)));
        let color = if state == Reply {
            cx.theme().muted_foreground
        } else {
            cx.theme().primary
        };
        let tick = || BrandMark::icon(icon, 14.).text_color(color);
        h_flex()
            .id(id)
            .flex_shrink_0()
            .pt_1()
            .child(tick())
            .when(state == Answered, |row| {
                row.child(div().ml(px(-7.)).child(tick()))
            })
            .aria_label(hint)
            .tooltip(UiSurface::hint(hint))
            .test_support()
    };
    let sent = qb
        .last_prompt
        .as_ref()
        .filter(|_| has_panel && !in_review)
        .map(|prompt| {
            let state = if run.answered() {
                TranscriptMark::Answered
            } else if run.cancelled || run.error_text.is_some() {
                TranscriptMark::Interrupted
            } else if run.received {
                TranscriptMark::Received
            } else {
                TranscriptMark::Sending
            };
            h_flex()
                .id("quick-bar-question")
                .gap_2()
                .w_full()
                .items_start()
                .child(div().flex_1().min_w_0().child(UiSurface::selectable_text(
                    "voice-example-question",
                    qb.question(prompt).to_owned(),
                    cx,
                )))
                .child(mark(state, None, cx))
        });
    let search = qb.searching()
        && !win.on_local_voice_page(cx)
        && !preparing
        && !listening
        && run.stop_run.is_none();
    let earlier = std::mem::take(&mut run.earlier);
    let inline_panel = (has_panel && !in_review).then(|| {
        render_quick_bar_inline_panel(
            run,
            &qb,
            speech_active,
            listening || preparing,
            live,
            has_draft,
            cx,
        )
    });
    let close = Btn::symbol(
        "quick-bar-close",
        if live {
            label("End voice session", "Terminar conversación")
        } else if listening || in_review {
            label("Cancel", "Cancelar")
        } else {
            label("Close Quick Bar", "Cerrar barra")
        },
        if live {
            LucideIcon::Square
        } else {
            LucideIcon::X
        },
        cx.listener(|this, _, window, cx| this.escape_quick_bar(window, cx)),
    );
    let narrow = window.viewport_size().width < px(660.);
    let has_content = has_draft
        || !demo
            && qb
                .attached_selection
                .as_deref()
                .is_some_and(|s| !s.trim().is_empty());
    let results = (search && has_draft).then(|| {
        let hits = search_pages(&qb.model.draft);
        let mut rows =
            v_flex()
                .id("quick-bar-results")
                .min_w_0()
                .gap_1()
                .when(hits.is_empty(), |r| {
                    r.child(UiSurface::quiet(
                        label("No matches in Cloak", "Sin resultados en Cloak"),
                        cx,
                    ))
                });
        for (i, entry) in hits.into_iter().take(3).enumerate() {
            let open = cx.listener(move |this, _, w, cx| this.open_quick_result(entry, w, cx));
            let title = format!("{} · {}", entry.title, entry.sphere_label);
            let row = Btn::interactive(("quick-result", i), open)
                .small()
                .ghost()
                .w_full()
                .accessibility_label(title)
                .child(
                    h_flex()
                        .w_full()
                        .min_w_0()
                        .gap_2()
                        .child(BrandMark::icon(entry.squircle.0, 13.))
                        .child(div().flex_1().min_w_0().truncate().child(entry.title))
                        .child(UiSurface::quiet(entry.sphere_label, cx))
                        .when(i == 0, |r| r.child(UiSurface::quiet("↵", cx))),
                );
            rows = rows.child(row);
        }
        rows.child(UiSurface::quiet(
            label(
                "Draft clears on close. Open in Chat to keep it.",
                "Al cerrar se borra el borrador. Ábrelo en Chat para conservarlo.",
            ),
            cx,
        ))
    });
    let transcript = live
        .then(|| qb.last_sent_thread_id.clone())
        .flatten()
        .map(|tid| {
            Btn::symbol(
                "voice-history",
                label("Show conversation", "Ver conversación"),
                LucideIcon::MessageSquare,
                cx.listener(move |this, _, w, cx| {
                    if this.voice_call(cx) {
                        this.navigate_destination(
                            CloakDestination::Chat {
                                item_id: Some(tid.clone()),
                            },
                            w,
                            cx,
                        );
                    }
                }),
            )
        });
    let inline_mic = (placement == QuickBarPlacement::InlineVoice)
        .then(|| mic.take())
        .flatten();
    let actions = UiSurface::row_wrap()
        .gap_1()
        .children(inline_mic)
        .when_some(qb.review.as_ref(), |row, _| {
            row.child(
                Btn::symbol(
                    "quick-bar-save-review",
                    label("Save draft to Inbox", "Guardar borrador"),
                    LucideIcon::Inbox,
                    cx.listener(|this, _, w, cx| this.finish_quick_review(true, w, cx)),
                )
                .primary(),
            )
        })
        .when(!in_review, |row| {
            row.when(
                qb.offer_mac_mic && !listening && !preparing && voice.live_mic_available,
                |r| {
                    r.child(
                        Btn::interactive(
                            "voice-try-mac-mic",
                            cx.listener(|this, _, w, cx| {
                                this.start_quick_dictation(MicTrigger::MacMic, w, cx)
                            }),
                        )
                        .small()
                        .outline()
                        .icon(LucideIcon::Mic)
                        .label(label("Try Mac mic", "Probar micrófono del Mac"))
                        .tooltip(label("Use for this session", "Solo para esta sesión"))
                        .disabled(busy),
                    )
                },
            )
            .when(!live && demo && preparing, |r| {
                r.child(UiSurface::quiet(
                    if has_draft {
                        label("Asking…", "Preguntando…")
                    } else {
                        label("Transcribing…", "Transcribiendo…")
                    },
                    cx,
                ))
            })
            .when(missing, |r| {
                r.child(
                    Btn::interactive(
                        "voice-example-models",
                        cx.listener(|this, _, w, cx| {
                            this.navigate_destination(
                                CloakDestination::Local {
                                    sub: cloak_platform::chrome::LocalSubRoute::Models,
                                },
                                w,
                                cx,
                            );
                        }),
                    )
                    .small()
                    .outline()
                    .label(label("Set up model", "Configurar modelo")),
                )
            })
            .children(sample)
            .children(routes)
            .when(!landing && !listening, |row| row.children(lang_menu))
            .when(listening, |row| {
                let (status_id, status) = if stopping {
                    ("voice-finishing", label("Finishing…", "Terminando…"))
                } else if live && speaking {
                    ("voice-speaking", label("Speaking…", "Hablando…"))
                } else if live && speech_active {
                    (
                        "voice-rendering",
                        label("Preparing voice…", "Preparando voz…"),
                    )
                } else if live && preparing {
                    ("voice-asking", label("Asking…", "Preguntando…"))
                } else if screen.is_some() {
                    ("voice-screen", label("Live Screen", "Pantalla en vivo"))
                } else if guiding {
                    (
                        "voice-task",
                        label("Listening for directions", "Escuchando instrucciones"),
                    )
                } else if level.is_none() {
                    ("voice-starting", label("Starting…", "Iniciando…"))
                } else {
                    ("voice-listening", label("Listening…", "Escuchando…"))
                };
                row.child(
                    div()
                        .id(status_id)
                        .child(UiSurface::quiet(status, cx))
                        .test_support(),
                )
            })
            .when(has_draft && !listening && !missing, |row| {
                row.child(qb_action_btn(
                    "quick-bar-save-inbox",
                    label("Save to Inbox", "Guardar"),
                    LucideIcon::Inbox,
                    preparing,
                    WorkspaceWindow::save_quick_bar_draft_to_private_inbox,
                    cx,
                ))
            })
            .when(
                !landing && !listening && !preparing && (!demo || has_draft),
                |row| {
                    row.child(qb_action_btn(
                        "quick-bar-open-in-chat",
                        label("Open in Chat", "Abrir en Chat"),
                        LucideIcon::MessageSquare,
                        preparing,
                        WorkspaceWindow::open_quick_bar_in_chat,
                        cx,
                    ))
                },
            )
            .when(has_content && !missing && !listening && !preparing, |row| {
                let ask = label("Ask", "Preguntar");
                let button = if search {
                    Btn::v_win_act(
                        "quick-bar-send",
                        ask,
                        Btn::Primary,
                        |this, w, cx| {
                            this.submit_quick_bar_send(w, cx);
                        },
                        cx,
                    )
                } else {
                    qb_action_btn(
                        "quick-bar-send",
                        ask,
                        LucideIcon::ArrowUp,
                        false,
                        WorkspaceWindow::submit_quick_bar_send,
                        cx,
                    )
                    .primary()
                };
                row.child(button)
            })
        })
        .children(transcript)
        .when(!landing, |r| {
            r.child(div().relative().child(close).children(win.voice_ring(
                "close",
                "Stop voice",
                "voice controls",
                true,
                false,
                cx,
            )))
        });
    let editor = match qb.review.as_ref() {
        Some(editor) => Textarea::new(editor)
            .accessibility_id("quick-bar-draft")
            .aria_label(label("Draft", "Borrador"))
            .w_full()
            .h(px(92.))
            .into_any_element(),
        None => input_el,
    };
    let transcript = (has_panel && !in_review).then(|| {
        v_flex()
            .id("voice-paragraphs")
            .w_full()
            .min_h_0()
            .gap_2()
            .max_h((window.viewport_size().height * 0.32).clamp(px(108.), px(376.)))
            .overflow_y_scroll()
            .track_scroll(&qb.transcript_scroll)
            .children(source)
            .children(earlier.into_iter().enumerate().map(|(i, (state, text))| {
                let content = if state == TranscriptMark::Reply {
                    &text
                } else {
                    qb.question(&text)
                };
                h_flex()
                    .items_start()
                    .gap_2()
                    .flex_shrink_0()
                    .child(div().flex_1().min_w_0().child(UiSurface::selectable_text(
                        format!("voice-history-{i}"),
                        content,
                        cx,
                    )))
                    .child(mark(state, Some(i), cx))
            }))
            .children(sent)
            .children(inline_panel)
    });
    let tokens = cloak_ui_kit::ThemeTokens::of(cx);
    let strip = v_flex()
        .id("quick-bar-surface")
        .w_full()
        .flex_shrink_0()
        .gap_2()
        .when_else(
            placement == QuickBarPlacement::InlineVoice,
            |s| {
                s.rounded(px(cloak_ui_kit::ThemeTokens::RADIUS_CARD))
                    .border_1()
                    .border_color(tokens.border_subtle)
                    .bg(tokens.card_surface)
                    .px_4()
                    .py_3()
            },
            |s| {
                s.max_h((window.viewport_size().height * 0.72).max(px(220.)))
                    .overflow_y_scroll()
                    .px_4()
                    .py_2()
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .bg(cx.theme().background)
            },
        )
        .on_action(
            cx.listener(|this, _: &gpui_kit::base::input::Escape, window, cx| {
                this.escape_quick_bar(window, cx);
            }),
        )
        .children(crown)
        .child(if narrow {
            v_flex().gap_1().child(editor).child(actions.justify_end())
        } else {
            h_flex()
                .gap_1()
                .child(div().flex_1().min_w_0().child(editor))
                .child(actions)
        })
        .children(results)
        .when_some(qb.last_status, |el, msg| {
            el.child(
                UiSurface::quiet(msg, cx)
                    .id("quick-bar-status")
                    .test_support(),
            )
        })
        .children(selection_bar)
        .children(transcript)
        .test_support()
        .into_any_element();
    (mic, strip)
}

type QbAct = fn(&mut WorkspaceWindow, &mut Window, &mut Context<WorkspaceWindow>) -> bool;

fn qb_action_btn(
    id: &'static str,
    lbl: &'static str,
    icon: LucideIcon,
    disabled: bool,
    run: QbAct,
    cx: &Context<WorkspaceWindow>,
) -> Button {
    Btn::symbol(
        id,
        lbl,
        icon,
        cx.listener(move |this, _, window, cx| {
            let _ = run(this, window, cx);
        }),
    )
    .disabled(disabled)
}

fn render_quick_bar_inline_panel(
    run: QuickBarRunView,
    qb: &QuickBarOverlayState,
    speech_active: bool,
    busy: bool,
    live: bool,
    has_draft: bool,
    cx: &Context<WorkspaceWindow>,
) -> AnyElement {
    let t = cx.theme();
    let es = qb.spanish();
    let label = |en, spanish| Format::pick(es, spanish, en);
    let completed = run.activity_label.is_none() && run.error_text.is_none() && !run.cancelled;
    UiSurface::rounded("quick-bar-answer-panel", cx)
        .p_2p5()
        .gap_1p5()
        .border_color(if run.error_text.is_some() {
            t.warning
        } else {
            t.border
        })
        .when_some(run.activity_label, |el, activity| {
            let lbl = div()
                .id("quick-bar-activity")
                .text_xs()
                .font_semibold()
                .text_color(t.primary)
                .child(activity)
                .test_support();
            let stop = run.stop_run.map(|target| {
                Btn::act(
                    "quick-bar-stop",
                    if live {
                        label("Stop reply", "Detener respuesta")
                    } else {
                        label("Stop", "Detener")
                    },
                    Btn::Danger,
                    cx.listener(move |this, _, _, cx| {
                        if this
                            .shell_overlay_state(cx)
                            .and_then(|st| st.quick_bar.active_run.as_ref())
                            == Some(&target)
                        {
                            this.stop_voice_answer(cx);
                            this.refresh_all_stores(cx);
                            cx.notify();
                        }
                    }),
                )
            });
            el.child(UiSurface::bar().justify_between().child(lbl).children(stop))
        })
        .when_some(run.error_text, |el, err| {
            el.child(
                div()
                    .id("quick-bar-error")
                    .w_full()
                    .max_h(px(160.))
                    .overflow_y_scroll()
                    .child(
                        UiSurface::selectable_text("quick-bar-error-content", err, cx)
                            .text_color(t.warning),
                    )
                    .test_support(),
            )
        })
        .when(run.cancelled, |el| {
            el.child(
                UiSurface::quiet(label("Request stopped.", "Solicitud detenida."), cx)
                    .id("quick-bar-cancelled")
                    .test_support(),
            )
        })
        .when_some(run.answer_text, |el, answer| {
            let text = div()
                .id("quick-bar-answer-text")
                .w_full()
                .max_h(px(200.))
                .overflow_y_scroll()
                .child(if completed {
                    TextView::markdown("quick-bar-answer-content", answer.clone())
                        .w_full()
                        .min_w_0()
                        .selectable(true)
                        .selection_format(SelectionFormat::SourceAcrossStyles)
                        .image_source(|_| "icons/image-off.svg".into())
                        .link(|_, _| None)
                        .into_any_element()
                } else {
                    UiSurface::selectable_text("quick-bar-answer-content", answer.clone(), cx)
                        .into_any_element()
                })
                .test_support();
            let note = UiSurface::quiet(run.footer.unwrap_or_default(), cx);
            if !completed {
                return el.child(text).child(note);
            }
            if live {
                return el.child(text);
            }
            let language = qb.language.or_else(|| {
                (qb.source.as_deref() == Some(SAMPLE_CLAUSE)).then_some(&SPEECH_LANGUAGES[0])
            });
            let spoken = answer.clone();
            let speech_id = qb.speech_id();
            let read_label = if speech_active {
                label("Stop reading", "Detener lectura")
            } else {
                label("Read aloud", "Leer en voz alta")
            };
            let read = Button::new("quick-bar-speak")
                .ghost()
                .icon(if speech_active {
                    LucideIcon::Square
                } else {
                    LucideIcon::Volume2
                })
                .disabled((busy && !speech_active) || speech_id.is_none())
                .accessibility_label(read_label)
                .tooltip(read_label)
                .on_click(cx.listener(move |this, _, _, cx| {
                    let Some(id) = speech_id.as_deref() else {
                        return;
                    };
                    if !this
                        .shell_overlay_state(cx)
                        .is_some_and(|st| st.quick_bar.speech_id().as_deref() == Some(id))
                    {
                        return;
                    }
                    if speech_active {
                        this.service.voice_stop_playback_for(Some(id));
                    } else if this.quick_bar_actions_allowed(cx) {
                        match this.service.voice_speak_reply(id, &spoken, language, false) {
                            Ok(_) => this.set_quick_bar_status("", cx),
                            Err(reason) => this.set_quick_bar_status(&reason, cx),
                        }
                    }
                }));
            let copy = Button::new("quick-bar-copy-answer")
                .ghost()
                .icon(LucideIcon::Copy)
                .tooltip(label("Copy", "Copiar"))
                .accessibility_label(label("Copy answer", "Copiar respuesta"))
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(answer.clone()));
                    this.set_quick_bar_status(Format::pick(es, "Copiado.", "Copied."), cx);
                }));
            let review = Btn::symbol(
                "quick-bar-review",
                label("Edit draft", "Editar borrador"),
                LucideIcon::Pencil,
                cx.listener(|this, _, w, cx| this.edit_quick_answer(w, cx)),
            )
            .disabled(busy || has_draft);
            let save = qb_action_btn(
                "quick-bar-save-answer-inbox",
                label("Save answer", "Guardar respuesta"),
                LucideIcon::Inbox,
                busy,
                WorkspaceWindow::save_quick_bar_to_private_inbox,
                cx,
            );
            el.child(text).child(
                UiSurface::row_wrap().justify_between().child(note).child(
                    UiSurface::row_wrap()
                        .child(read)
                        .child(copy)
                        .child(review)
                        .child(save),
                ),
            )
        })
        .test_support()
        .into_any_element()
}
