use super::*;

impl WorkspaceWindow {
    pub(super) fn render_managed_session_card(
        &self,
        rt: &NotebookRuntimeState,
        sel_doc: Option<&NotebookDocument>,
        locked: bool,
        mode: BreakUiMode,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let (fixture, is_normal, install_busy) = (
            self.service.is_fixture_mode(),
            mode == BreakUiMode::Normal,
            rt.install_busy(),
        );
        let live = !locked && !fixture && is_normal;
        let needs_install = live && rt.probe_loaded && rt.probe.marimo_bin.is_none();
        let live_sess = self.session.read(cx);
        let blocked = marimo_install_blocker(
            live_sess.security_profile,
            live_sess.offline_session_enforced,
            live_sess.tor_available,
            &rt.probe,
        );
        let runtime_summary = format_runtime_probe_summary(
            fixture,
            is_normal,
            locked,
            rt.probe_busy,
            rt.probe_loaded,
            &rt.probe,
            blocked.as_deref(),
        );
        let (pill_lbl, pill_tone_raw, detail_line) =
            format_session_phase_summary(&rt.session_phase);
        let pill_tone = map_session_tone(pill_tone_raw);

        let is_running = rt.session_phase.is_running();
        let mode_locked = rt.session_phase.active_session().is_some();
        let can_start = live
            && !install_busy
            && !mode_locked
            && rt.probe.marimo_bin.is_some()
            && sel_doc.is_some();
        let act = |id, lbl: &str, kind, dis, f: fn(&Self, &mut Context<Self>)| {
            Self::nb_btn(id, lbl.to_owned(), (kind, dis), f, cx)
        };
        let mode_toggle = h_flex().gap_1().children(
            [
                ("nb-session-mode-edit", "Edit", false),
                ("nb-session-mode-run", "Run (Read-Only)", true),
            ]
            .map(|(id, lbl, ro)| {
                let kind = if rt.session_read_only == ro {
                    Btn::Primary
                } else {
                    Btn::Ghost
                };
                Self::nb_btn(
                    id,
                    lbl,
                    (kind, mode_locked),
                    move |w, cx| {
                        w.update_notebook_rt(cx, |s, cx| {
                            s.session_read_only = ro;
                            cx.notify();
                        });
                    },
                    cx,
                )
            }),
        );
        let heading = UiSurface::row_wrap()
            .gap_2()
            .child(UiSurface::heading_xs("Local marimo session"))
            .child(StatusPill::label(pill_lbl, pill_tone, cx));
        let start = act(
            "nb-session-start-btn",
            "Start Session",
            Btn::active_kind(can_start),
            !can_start,
            Self::start_managed_marimo_session,
        );
        let copy_lbl = match &rt.token_copied_at {
            Some(ts) => format!("Copy Token (copied {ts})"),
            None => "Copy Token".to_owned(),
        };
        let show_details = rt.show_runtime_details;
        let details_btn = Self::nb_btn(
            "nb-runtime-details-toggle",
            Format::pick(show_details, "Hide details", "Details"),
            (Btn::Ghost, false),
            |w, cx| {
                w.update_notebook_rt(cx, |s, cx| {
                    s.show_runtime_details = !s.show_runtime_details;
                    cx.notify();
                });
            },
            cx,
        );
        let show_session_controls = rt.probe.marimo_bin.is_some() || mode_locked;
        let mut bar = ActionBar::new("nb-session-bar").leading(heading);
        if show_session_controls {
            bar = bar.secondary(mode_toggle);
        }
        bar = bar
            .secondary(Self::nb_btn(
                "nb-runtime-recheck-btn",
                "Recheck Runtime",
                (Btn::Ghost, !live || rt.probe_busy || install_busy),
                |w, cx| w.refresh_notebook_runtime_probe(true, cx),
                cx,
            ))
            .secondary(details_btn);
        if is_running {
            bar = bar
                .secondary(start)
                .secondary(act(
                    "nb-session-copy-token-btn",
                    &copy_lbl,
                    Btn::Ghost,
                    locked || rt.session_token.is_none(),
                    Self::copy_managed_session_token,
                ))
                .primary(act(
                    "nb-session-open-btn",
                    "Open Session",
                    Btn::Primary,
                    locked,
                    Self::open_managed_marimo_session,
                ));
        } else if show_session_controls {
            bar = if can_start {
                bar.primary(start)
            } else {
                bar.secondary(start)
            };
        }
        if mode_locked {
            bar = bar.danger(Self::nb_btn(
                "nb-session-stop-btn",
                "Stop Session",
                (Btn::Danger, false),
                |w, cx| w.stop_managed_marimo_session("Stopped managed marimo session.", cx),
                cx,
            ));
        }

        let status_line = if matches!(rt.session_phase, MarimoSessionPhase::Idle) {
            if needs_install {
                None
            } else if rt.probe.marimo_bin.is_some() {
                Some(if sel_doc.is_none() {
                    "Save or select a notebook below, then click Start Session.".to_owned()
                } else {
                    "Click Start Session to run this notebook in your browser.".to_owned()
                })
            } else {
                Some(detail_line)
            }
        } else {
            Some(detail_line)
        };
        let mut card = UiSurface::card("notebooks-managed-session-card", cx)
            .child(bar.render(cx))
            .when_some(status_line, |c, line| c.child(UiSurface::quiet(line, cx)))
            .child(UiSurface::quiet(runtime_summary, cx))
            .when_some(rt.session_notice.clone(), |c, note| {
                c.child(
                    PostureBanner::new(NoticeTone::InfoBlue, "Session Status")
                        .body(note)
                        .render(cx),
                )
            });

        if needs_install {
            let generation = rt.install_gen;
            let copy = |text: String, notice: &'static str| {
                cx.listener(move |this, _: &ClickEvent, _, cx| {
                    if !this.notebook_live_ready(cx) {
                        return;
                    }
                    this.update_notebook_rt(cx, |st, cx| {
                        if st.install_gen == generation && st.probe.marimo_bin.is_none() {
                            cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
                            st.install_notice = Some(notice.into());
                            cx.notify();
                        }
                    });
                })
            };
            let cmd =
                marimo_install_command(rt.probe.uv_bin.is_some(), rt.probe.python_bin.is_some());
            let install_dis = install_busy || blocked.is_some() || rt.probe_busy || mode_locked;
            let controls = UiSurface::row_wrap()
                .child(act(
                    "nb-install-marimo",
                    &format!("Install marimo {PINNED_MARIMO_VERSION}"),
                    Btn::active_kind(!install_dis),
                    install_dis,
                    Self::start_marimo_install,
                ))
                .when(install_busy, |row| {
                    row.child(Self::nb_btn(
                        "nb-cancel-install",
                        "Cancel Install",
                        (Btn::Danger, false),
                        move |w, cx| {
                            w.update_notebook_rt(cx, |st, cx| {
                                if st.install_gen == generation && st.install_busy() {
                                    st.cancel_install();
                                    st.install_notice = Some("Installation cancelled.".into());
                                    cx.notify();
                                }
                            });
                        },
                        cx,
                    ))
                });
            let url = format!("https://pypi.org/project/marimo/{PINNED_MARIMO_VERSION}/");
            let s = self.session.read(cx);
            let source = Link::new("nb-marimo-source").text_xs().child(url.clone());
            let source = if s.offline_session_enforced
                || s.security_profile != SecurityProfile::PrivateCloud
            {
                source.on_click(copy(url, "Copied the marimo package URL."))
            } else {
                source.href(url)
            };
            card = card.child(controls).child(source);
            if show_details {
                card = card.child(
                    UiSurface::rounded("nb-install-command-details", cx)
                        .p_2()
                        .gap_1()
                        .bg(cx.theme().background)
                        .child(UiSurface::quiet(
                            "Manual install command (runs locally in your terminal):",
                            cx,
                        ))
                        .child(UiSurface::selectable_mono(
                            "nb-install-command-text",
                            cmd.clone(),
                            cx,
                        ))
                        .child(Btn::act(
                            "nb-copy-install-command",
                            "Copy Install Command",
                            Btn::Ghost,
                            copy(cmd, "Copied the marimo install command."),
                        )),
                );
            }
            let phase_banner = match &rt.install_phase {
                MarimoInstallPhase::Installing { stage } => {
                    Some((NoticeTone::InfoBlue, "Installing marimo", stage.clone()))
                }
                MarimoInstallPhase::Failed { reason } => {
                    Some((NoticeTone::ErrorRed, "Installation stopped", reason.clone()))
                }
                MarimoInstallPhase::Idle => None,
            };
            if let Some((tone, title, body)) = phase_banner {
                card = card.child(PostureBanner::new(tone, title).body(body).render(cx));
            }
        } else if show_details {
            let port = rt.probe.configured_port;
            let path = rt
                .probe
                .marimo_bin
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_else(|| "Not detected".into());
            card = card.child(
                UiSurface::rounded("nb-runtime-tech-details", cx)
                    .p_2()
                    .gap_1()
                    .bg(cx.theme().background)
                    .child(UiSurface::selectable_mono(
                        "nb-runtime-probe-summary",
                        format!("marimo binary: {path}\nLoopback port: 127.0.0.1:{port}"),
                        cx,
                    )),
            );
        }
        if live && let Some(note) = &rt.install_notice {
            let dismiss = Self::nb_btn(
                "nb-dismiss-install-notice",
                "Dismiss",
                (Btn::Ghost, false),
                |w, cx| {
                    w.update_notebook_rt(cx, |st, cx| {
                        st.install_notice = None;
                        cx.notify();
                    });
                },
                cx,
            );
            card = card.child(bordered_alert_card(
                None,
                NoticeTone::InfoBlue,
                "marimo Setup",
                "nb-install-notice-text",
                note.clone(),
                Some(dismiss.into_any_element()),
                cx,
            ));
        }
        if !rt.session_logs.is_empty() && !locked {
            let tail = rt.session_logs.tail_text();
            card = card.child(
                UiSurface::rounded("nb-session-log-tail-box", cx)
                    .max_h(px(140.))
                    .overflow_y_scroll()
                    .p_2()
                    .rounded(px(ThemeTokens::RADIUS_ROW))
                    .bg(cx.theme().background)
                    .child(UiSurface::quiet(
                        "Live stdout / stderr (session token redacted)",
                        cx,
                    ))
                    .child(UiSurface::selectable_mono("nb-session-log-tail", tail, cx)),
            );
        }
        card
    }
}
