//! Cross-platform GPUI Quill workspace.

use crate::spheres::local::state::{ensure_local_inputs, local_ui_entity};
use crate::workspace::WorkspaceWindow;
use cloak_core::skycloak::{
    CompletionVerdict, CuaDriverProbe, LiteStepStatus, PacingState, SkycloakMode,
    UncertainCallResolution,
};
use cloak_desktop_service::domains::agent_home::connected_task_id;
use cloak_ui_kit::{
    ActionBar, Btn, FormPageBuilder, Format, NoticeTone, PageHeader, PostureBanner, Row,
    ThemeTokens, UiSurface,
};
use gpui_kit::component::{Sizable as _, input::Input, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

const fn wal_status_label(status: LiteStepStatus) -> &'static str {
    match status {
        LiteStepStatus::Pending => "Pending",
        LiteStepStatus::Committed => "Committed",
        LiteStepStatus::Rejected => "Rejected",
        LiteStepStatus::Uncertain => "Uncertain",
    }
}

fn driver_status_text(probe: &CuaDriverProbe) -> String {
    if !probe.installed {
        format!(
            "{} · Optional driver not installed (not required in Guide mode).",
            probe.accessibility_backend
        )
    } else if probe.verified {
        format!("{} · Verified locally.", probe.accessibility_backend)
    } else {
        format!("{} · {}", probe.accessibility_backend, probe.status_summary)
    }
}

impl WorkspaceWindow {
    fn set_skycloak_notice(&self, msg: String, cx: &mut Context<Self>) {
        self.update_local_ui(cx, |st| st.skycloak_notice = Some(msg));
    }

    fn run_skycloak_lite_check_async(&mut self, cx: &mut Context<Self>) {
        if self.session.read(cx).locked || self.is_any_break_ui_active(cx) {
            return;
        }
        let start_svc_gen = self.session.read(cx).service_generation;
        let my_gen = local_ui_entity(&self.window_id, cx).update(cx, |st, cx| {
            if st.skycloak_busy {
                return None;
            }
            st.skycloak_gen = st.skycloak_gen.saturating_add(1);
            st.skycloak_busy = true;
            st.skycloak_notice = Some("Running simulation…".into());
            cx.notify();
            Some(st.skycloak_gen)
        });
        let Some(my_gen) = my_gen else {
            return;
        };
        let (service, win_id) = (self.service.clone(), self.window_id.clone());
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { service.skycloak_run_lite_verification() })
                .await;
            let _ = this.update(cx, |this, cx| {
                let live_sess = this.session.read(cx);
                if live_sess.locked || live_sess.service_generation != start_svc_gen {
                    return;
                }
                local_ui_entity(&win_id, cx).update(cx, |st, cx| {
                    if st.skycloak_gen != my_gen {
                        return;
                    }
                    st.skycloak_busy = false;
                    st.skycloak_notice = Some(match result {
                        Ok(snap) => snap
                            .last_lite_report
                            .as_ref()
                            .map(|r| {
                                format!(
                                    "Lite check {} finished ({} steps, {}).",
                                    r.run_id,
                                    r.steps_executed,
                                    Format::pick(r.passed, "all checks passed", "check failed")
                                )
                            })
                            .unwrap_or_else(|| "Lite check finished.".into()),
                        Err(err) => format!("Lite check did not complete: {err}"),
                    });
                    cx.notify();
                });
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn render_agent_controls(
        &self,
        narrow_320: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        ensure_local_inputs(&self.window_id, window, cx);
        let locked = self.session.read(cx).locked;
        let mut snap = self.service.skycloak_snapshot();
        let ui = local_ui_entity(&self.window_id, cx).read(cx);
        let (busy, notice, show_details) = (
            ui.skycloak_busy,
            ui.skycloak_notice.clone(),
            ui.skycloak_show_details,
        );
        if let Some(focus) = ui.quill_focus_task {
            snap.active_pacing_gates
                .sort_by_key(|gate| connected_task_id(&gate.thread_id) != Some(focus));
        }
        let has_running_tasks = !snap.active_pacing_gates.is_empty();
        let has_held_inputs = snap.has_unresolved_held_inputs || !snap.held_inputs.is_empty();
        let in_recovery =
            snap.admission_open && snap.uncertain_calls.iter().any(|u| u.is_unresolved());
        let watching = snap.live_screen.is_some_and(|screen| screen.active);
        let can_stop = watching
            || has_running_tasks
            || has_held_inputs
            || snap.active_lease.is_some()
            || in_recovery
            || snap.mode == SkycloakMode::Act;
        let header_actions = can_stop.then(|| {
            ActionBar::new("local-skycloak-header-actions")
                .danger(Btn::view(
                    "local-skycloak-emergency-stop",
                    "Stop all tasks",
                    Btn::Danger,
                    false,
                    |this, cx| {
                        let r = this.service.skycloak_emergency_stop("owner_stop_button");
                        this.clear_quill_view(cx);
                        let message = if r.has_unresolved_held_inputs {
                            "Stop requested. Some inputs still need review."
                        } else {
                            "Stop requested for all tasks."
                        };
                        this.set_skycloak_notice(message.into(), cx);
                    },
                    cx,
                ))
                .render(cx)
        });
        let mode_tone = if !snap.admission_open {
            NoticeTone::SecurityOrange
        } else if snap.mode == SkycloakMode::Act {
            NoticeTone::InfoBlue
        } else {
            NoticeTone::LiveGreen
        };
        let held_val = if snap.has_unresolved_held_inputs {
            format!(
                "{} held. Check for keys or buttons still pressed.",
                snap.held_inputs.len()
            )
        } else if snap.held_inputs.is_empty() {
            "No keys or buttons held".to_owned()
        } else {
            format!("{} held", snap.held_inputs.len())
        };
        let last_action = if let Some(a) = &snap.last_completion_assessment {
            format!("{} · {}", a.verdict.label(), a.summary)
        } else if snap.last_emergency_stop.is_some() {
            "Stop requested".to_owned()
        } else if snap.idempotency_records > 0 {
            format!(
                "{} recorded",
                Format::plural(snap.idempotency_records, "action", "actions")
            )
        } else {
            "No desktop actions yet".to_owned()
        };
        let mode_body = if !snap.admission_open {
            "Desktop actions are stopped. Resume Guide when ready.".to_owned()
        } else if watching {
            "Live Screen can press buttons you name in one window.".to_owned()
        } else if snap.mode == SkycloakMode::Guide {
            "Supervising model steps. Desktop clicks and typing stay off.".to_owned()
        } else {
            snap.driver_probe.status_summary.clone()
        };
        let details_open = show_details;
        let mut posture_bar = ActionBar::new("local-skycloak-posture-actions")
            .secondary(Btn::view(
                "local-skycloak-mode-guide",
                "Guide mode (default)",
                if snap.mode == SkycloakMode::Guide {
                    Btn::Primary
                } else {
                    Btn::Ghost
                },
                locked || snap.mode == SkycloakMode::Guide,
                |this, cx| {
                    let msg = match this.service.skycloak_set_mode(SkycloakMode::Guide, None) {
                        Ok(_) => "Quill is in Guide mode. You control the desktop.".into(),
                        Err(e) => e.to_string(),
                    };
                    this.set_skycloak_notice(msg, cx);
                },
                cx,
            ))
            .secondary(Btn::view(
                "local-skycloak-details-toggle",
                Format::pick(details_open, "Hide details", "Details"),
                Btn::Ghost,
                false,
                |this, cx| {
                    this.update_local_ui(cx, |st| {
                        st.skycloak_show_details = !st.skycloak_show_details
                    });
                },
                cx,
            ));
        if !snap.admission_open {
            posture_bar = posture_bar.primary(Btn::view(
                "local-skycloak-reopen",
                "Resume Guide",
                Btn::Primary,
                locked,
                |this, cx| {
                    let msg = match this.service.skycloak_reopen_admission() {
                        Ok(_) => "Guide resumed.".into(),
                        Err(e) => e.to_string(),
                    };
                    this.set_skycloak_notice(msg, cx);
                },
                cx,
            ));
        }
        let kv_col = |(title, value): (&str, String)| {
            v_flex()
                .flex_basis(px(210.))
                .flex_grow(1.)
                .min_w_0()
                .gap_1()
                .child(UiSurface::heading_xs(title))
                .child(UiSurface::quiet(value, cx))
        };
        let mut posture_card = UiSurface::card("local-skycloak-posture-card", cx)
            .child(UiSurface::section_header(
                "Desktop access",
                (!watching)
                    .then(|| "Guide mode supervises model steps. It doesn’t click or type.".into()),
                cx,
            ))
            .child(
                PostureBanner::new(
                    mode_tone,
                    format!(
                        "{} · {}",
                        snap.mode.label(),
                        Format::pick(snap.admission_open, "Active", "Stopped")
                    ),
                )
                .body(mode_body)
                .render(cx),
            )
            .child(
                UiSurface::row_wrap().gap_3().items_start().children(
                    [("Last action", last_action), ("Keys and buttons", held_val)]
                        .into_iter()
                        .map(kv_col),
                ),
            );
        if details_open {
            posture_card = posture_card.child(
                UiSurface::rounded("local-skycloak-details", cx)
                    .p_2()
                    .gap_2()
                    .bg(ThemeTokens::of(cx).canvas)
                    .child(
                        UiSurface::row_wrap().gap_3().items_start().children(
                            [
                                (
                                    "Session",
                                    format!(
                                        "Epoch {} · Generation {}",
                                        snap.authority_epoch, snap.semantic_generation
                                    ),
                                ),
                                (
                                    "Action history",
                                    format!(
                                        "{} observations · {} action records · {} uncertain",
                                        snap.stored_observations,
                                        snap.idempotency_records,
                                        snap.uncertain_controller_actions
                                    ),
                                ),
                                (
                                    "Optional desktop driver",
                                    driver_status_text(&snap.driver_probe),
                                ),
                            ]
                            .into_iter()
                            .map(kv_col),
                        ),
                    )
                    .child(UiSurface::row_wrap().child(Btn::view(
                        "local-skycloak-recheck-driver",
                        "Check driver",
                        Btn::Ghost,
                        locked,
                        |this, cx| {
                            let u = this.service.skycloak_probe_driver();
                            this.set_skycloak_notice(driver_status_text(&u.driver_probe), cx);
                        },
                        cx,
                    ))),
            );
        }
        let posture_card = posture_card.child(posture_bar.render(cx));
        let guide_card = self.render_skycloak_guide_card(&snap, locked, window, cx);
        let lite_card = self.render_skycloak_lite_card(&snap, locked, busy, narrow_320, cx);
        let mut header = PageHeader::new("Agent controls")
            .subtitle("Guide running tasks and check desktop access.");
        if let Some(actions) = header_actions {
            header = header.right(actions);
        }
        let mut page =
            FormPageBuilder::new("local-skycloak-wrap").standalone(header.render(cx), cx);
        if let Some(msg) = notice {
            page = page.banner(NoticeTone::Neutral, "Quill status", Some(msg.into()), cx);
        }
        if snap.startup_reconciled_lite_steps > 0 {
            page = page.banner(
                NoticeTone::SecurityOrange,
                "Interrupted simulation",
                Some(
                    format!(
                        "{} steps need review. None were repeated.",
                        snap.startup_reconciled_lite_steps
                    )
                    .into(),
                ),
                cx,
            );
        }
        if self.service.platform_capabilities().supports_live_screen()
            && self.service.local_conversation_available()
        {
            page = page.standalone(self.live_screen_row(&snap, cx), cx);
        }
        page.standalone(guide_card, cx)
            .standalone(posture_card, cx)
            .standalone(lite_card, cx)
            .finish_scroll(cx)
    }

    fn live_screen_row(
        &self,
        snap: &cloak_desktop_service::SkycloakSnapshot,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let row = Row::new("Live Screen")
            .help("Say “Click Next”, “Cancel” or “Stop”. Changing windows ends control.");
        let status = snap.live_screen.map(|s| {
            let count = Format::plural(s.presses as usize, "button pressed", "buttons pressed");
            format!("{} · {count}", s.message)
        });
        let row = if snap.live_screen.is_some_and(|s| s.active) {
            row.subtitle(status.unwrap_or_default()).trailing(Btn::view(
                "quill-screen-stop",
                "Stop Live Screen",
                Btn::Danger,
                false,
                |this, cx| {
                    this.service.stop_live_screen();
                    cx.notify();
                },
                cx,
            ))
        } else if let Err(reason) = self.service.live_screen_availability() {
            row.subtitle(reason)
        } else if !self.voice_available {
            row.subtitle("Set up the microphone in Local → Voice.")
        } else if self.is_quick_bar_open(cx) {
            row.subtitle("Close Quick Bar to start voice control.")
        } else {
            row.subtitle(status.unwrap_or_else(|| {
                "Press named buttons in one Mac window for up to five minutes.".into()
            }))
            .trailing(Btn::v_win(
                "quill-screen-start",
                "Start voice control",
                Btn::Primary,
                false,
                |this, window, cx| {
                    this.update_local_ui(cx, |ui| ui.skycloak_notice = None);
                    if let Err(reason) = this.start_live_screen(window, cx) {
                        this.set_skycloak_notice(reason, cx);
                    }
                },
                cx,
            ))
        };
        UiSurface::card("quill-live-screen", cx).child(row.render(cx))
    }

    fn render_skycloak_guide_card(
        &self,
        snap: &cloak_desktop_service::SkycloakSnapshot,
        locked: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let mut card =
            UiSurface::card("local-skycloak-guide-card", cx).child(UiSurface::section_header(
                "Agent tasks",
                Some("Pause, step or redirect before the next model call.".into()),
                cx,
            ));
        if locked {
            return card.child(UiSurface::quiet("Unlock Cloak to see tasks.", cx));
        }
        if snap.active_pacing_gates.is_empty() {
            card = card.child(UiSurface::quiet("No tasks running.", cx));
            if let Some(a) = &snap.last_completion_assessment {
                let tone = match a.verdict {
                    CompletionVerdict::VerifiedComplete => NoticeTone::InfoBlue,
                    CompletionVerdict::IncompleteNeedsEvidence => NoticeTone::SecurityOrange,
                    CompletionVerdict::BlockedByUncertainCall => NoticeTone::ErrorRed,
                };
                card = card.child(
                    PostureBanner::new(tone, format!("Latest check · {}", a.verdict.label()))
                        .body(a.summary.clone())
                        .render(cx),
                );
            }
        } else {
            for (idx, gate) in snap.active_pacing_gates.iter().enumerate() {
                let (tid, rgen) = (gate.thread_id.clone(), gate.run_gen);
                let is_paused = matches!(gate.state, PacingState::Paused { .. });
                let (t_p, t_s, t_r, t_x) = (tid.clone(), tid.clone(), tid.clone(), tid.clone());
                let generation = self.session.read(cx).service_generation;
                let key = format!("{generation}-{tid}-{rgen}");
                let task = connected_task_id(&tid).map(|id| id.to_string()[..8].to_owned());
                let hint = task.as_ref().map_or_else(
                    || "Redirect this task…".to_owned(),
                    |id| format!("Redirect {id}…"),
                );
                let input = window.use_keyed_state(format!("sky-redirect-{key}"), cx, |w, cx| {
                    cloak_ui_kit::InputCap::capped_input(w, cx, hint, 1_024)
                });
                let redir_slot = input.clone();
                let title = self
                    .service
                    .workspace_thread_by_id(&tid)
                    .map(|t| t.title.clone())
                    .filter(|s| !s.trim().is_empty())
                    .or_else(|| {
                        task.map(|id| {
                            let label = gate.task_label.as_deref().unwrap_or("Connected task");
                            format!("{label} · {id}")
                        })
                    })
                    .unwrap_or_else(|| format!("Task {}", idx + 1));
                let stopped = matches!(gate.state, PacingState::Stopped { .. });
                let controls = UiSurface::row_wrap()
                    .id(format!("sky-controls-{key}"))
                    .child(Btn::view(
                        format!(
                            "skycloak-{}-{key}",
                            if is_paused { "resume" } else { "pause" }
                        ),
                        Format::pick(is_paused, "Resume", "Pause"),
                        Btn::Primary,
                        stopped,
                        move |this, cx| {
                            let res = if is_paused {
                                this.service.skycloak_resume_thread(&t_p, Some(rgen))
                            } else {
                                this.service.skycloak_pause_thread(
                                    &t_p,
                                    Some(rgen),
                                    "Owner paused in Quill",
                                )
                            };
                            this.update_local_ui(cx, |st| {
                                st.skycloak_notice = res.err().map(|e| e.to_string())
                            });
                        },
                        cx,
                    ))
                    .child(Btn::view(
                        format!("skycloak-pace-step-{key}"),
                        "Step Once",
                        Btn::Ghost,
                        stopped,
                        move |this, cx| {
                            let res = this.service.skycloak_step_thread(&t_s, Some(rgen));
                            this.update_local_ui(cx, |st| {
                                st.skycloak_notice = res.err().map(|e| e.to_string())
                            });
                        },
                        cx,
                    ))
                    .child(Btn::v_win(
                        format!("skycloak-pace-redirect-{key}"),
                        "Redirect",
                        Btn::Ghost,
                        stopped,
                        move |this, window, cx| {
                            let note = redir_slot.read(cx).value().trim().to_owned();
                            let res =
                                this.service
                                    .skycloak_redirect_thread(&t_r, Some(rgen), &note);
                            if res.is_ok() {
                                redir_slot.update(cx, |s, cx| s.set_value("", window, cx));
                            }
                            this.update_local_ui(cx, |st| {
                                st.skycloak_notice = res.err().map(|e| e.to_string())
                            });
                        },
                        cx,
                    ))
                    .when(
                        self.voice_available
                            && !stopped
                            && self.service.local_conversation_available()
                            && self.service.can_guide_by_voice(&tid, rgen),
                        |row| {
                            row.child(Btn::v_win(
                                format!("skycloak-voice-{key}"),
                                "Guide by voice",
                                Btn::Ghost,
                                self.is_quick_bar_open(cx),
                                move |this, window, cx| {
                                    this.guide_task_by_voice(&tid, rgen, window, cx)
                                },
                                cx,
                            ))
                        },
                    )
                    .child(Btn::view(
                        format!("skycloak-pace-stop-{key}"),
                        "Stop",
                        Btn::Danger,
                        stopped,
                        move |this, cx| {
                            let res = this.service.workspace_stop_thread_run(&t_x, Some(rgen));
                            this.update_local_ui(cx, |st| st.skycloak_notice = res.err());
                        },
                        cx,
                    ));
                card = card
                    .child(Row::sub(
                        title,
                        format!(
                            "{} · {} {}",
                            gate.activity_label("Running"),
                            gate.predictions_admitted,
                            Format::pick(
                                gate.predictions_admitted == 1,
                                "step started",
                                "steps started"
                            )
                        ),
                        controls,
                        cx,
                    ))
                    .child(Input::new(&input).small().w_full());
            }
        }
        let resolutions = [
            (
                "applied",
                "Applied",
                Btn::Primary,
                UncertainCallResolution::ConfirmedApplied,
            ),
            (
                "not",
                "Not Applied",
                Btn::Ghost,
                UncertainCallResolution::ConfirmedNotApplied,
            ),
            (
                "manual",
                "Checked",
                Btn::Ghost,
                UncertainCallResolution::DismissedAfterManualCheck,
            ),
        ];
        for uc in snap.uncertain_calls.iter().filter(|u| u.is_unresolved()) {
            let btns = UiSurface::row_wrap().children(resolutions.into_iter().map(
                |(slug, lbl, kind, res)| {
                    let ucid = uc.uncertain_call_id.clone();
                    Btn::view(
                        format!("skycloak-uc-{slug}-{ucid}"),
                        lbl,
                        kind,
                        locked,
                        move |this, cx| {
                            let _ = this.service.skycloak_reconcile_uncertain_call(&ucid, res);
                            cx.notify();
                        },
                        cx,
                    )
                },
            ));
            card = card.child(Row::sub(
                format!("Uncertain tool call: {}", uc.tool_name),
                format!("{} · {}", uc.uncertain_call_id, uc.interrupted_reason),
                btns,
                cx,
            ));
        }
        card
    }

    fn render_skycloak_lite_card(
        &self,
        snap: &cloak_desktop_service::SkycloakSnapshot,
        locked: bool,
        busy: bool,
        narrow_320: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let mut card = UiSurface::card("local-skycloak-lite-card", cx)
            .child(UiSurface::section_header(
                "Offline simulation",
                Some("Checks the controller without interacting with other apps.".into()),
                cx,
            ))
            .child(UiSurface::bar().child(Btn::view(
                "local-skycloak-run-lite",
                Format::pick(busy, "Running…", "Run Simulation"),
                Btn::Ghost,
                locked || busy,
                |this, cx| this.run_skycloak_lite_check_async(cx),
                cx,
            )));
        if let Some(report) = &snap.last_lite_report {
            let tone = if report.passed {
                NoticeTone::LiveGreen
            } else {
                NoticeTone::ErrorRed
            };
            card = card
                .child(
                    PostureBanner::new(
                        tone,
                        Format::pick(report.passed, "Simulation passed", "Simulation failed"),
                    )
                    .render(cx),
                )
                .children(report.checks.iter().enumerate().map(
                    |(idx, (label, passed, detail))| {
                        let status = Format::pick(*passed, "PASS", "FAIL");
                        v_flex()
                            .id(format!("skycloak-lite-check-{idx}"))
                            .w_full()
                            .min_w_0()
                            .px_2p5()
                            .py_1p5()
                            .rounded(px(ThemeTokens::RADIUS_ROW))
                            .bg(ThemeTokens::of(cx).control_surface)
                            .child(UiSurface::selectable_text(
                                format!("skycloak-lite-check-text-{idx}"),
                                format!("[{status}] {label}: {detail}"),
                                cx,
                            ))
                    },
                ));
        }
        if !snap.recent_lite_wal.is_empty() {
            let wal_lines: Vec<String> = snap
                .recent_lite_wal
                .iter()
                .take(if narrow_320 { 4 } else { 8 })
                .map(|r| {
                    let d = if r.detail.is_empty() {
                        &r.description
                    } else {
                        &r.detail
                    };
                    format!(
                        "#{} [{}] {} ({}) — {d}",
                        r.seq,
                        wal_status_label(r.status),
                        r.step_id,
                        r.kind
                    )
                })
                .collect();
            card = card.child(UiSurface::selectable_text(
                "local-skycloak-wal-log",
                wal_lines.join("\n"),
                cx,
            ));
        }
        card
    }
}
