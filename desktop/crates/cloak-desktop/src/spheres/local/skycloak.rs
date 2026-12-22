//! Cross-platform GPUI Skycloak workspace (`Local -> Skycloak`, zero Swift).
//!
//! Surfaces:
//! - Phase 1 Guide Spine: live `before_prediction` Pause / Step / Redirect / Stop controls,
//!   evidence-gated completion verdict, and per-call uncertain tool call reconciliation.
//! - Phase 2 Computer Controller: HMAC authority epoch, `StrictReconciler`, `HeldInputLedger`,
//!   MIT `cua-driver` probe, Always-Reachable Stop, and deterministic zero-LLM `Lite` WAL checks.

use crate::spheres::local::content_tools::read_input_trimmed;
use crate::spheres::local::state::{ensure_local_inputs, local_ui_entity};
use crate::workspace::WorkspaceWindow;
use cloak_core::skycloak::{
    CompletionVerdict, LiteStepStatus, PacingState, SkycloakMode, UncertainCallResolution,
};
use cloak_ui_kit::{
    ActionBar, Btn, FormPageBuilder, Format, MetricStrip, NoticeTone, PageHeader, PostureBanner,
    Row, ThemeTokens, UiSurface,
};
use gpui_kit::component::{ActiveTheme as _, Sizable as _, input::Input, v_flex};
use gpui_kit::*;

fn pacing_state_label(state: &PacingState, waiting: bool) -> String {
    match state {
        PacingState::Running => "Running".into(),
        PacingState::Paused { reason } if waiting => format!("Paused before next step ({reason})"),
        PacingState::Paused { reason } => format!("Pause queued ({reason})"),
        PacingState::StepOnce => "Single step queued".into(),
        PacingState::Stopped { reason } => format!("Stopped ({reason})"),
    }
}

fn wal_status_label(status: LiteStepStatus) -> &'static str {
    match status {
        LiteStepStatus::Pending => "Pending",
        LiteStepStatus::Committed => "Committed",
        LiteStepStatus::Rejected => "Rejected",
        LiteStepStatus::Uncertain => "Uncertain",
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
            st.skycloak_notice = Some("Running deterministic Lite controller check…".into());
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

    pub(crate) fn render_local_skycloak_page(
        &self,
        narrow_320: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        ensure_local_inputs(&self.window_id, window, cx);
        let locked = self.session.read(cx).locked;
        let snap = self.service.skycloak_snapshot();
        let ui = local_ui_entity(&self.window_id, cx).read(cx);
        let (busy, notice, redirect_input) = (
            ui.skycloak_busy,
            ui.skycloak_notice.clone(),
            ui.skycloak_redirect_input.clone(),
        );

        let header_actions = ActionBar::new("local-skycloak-header-actions")
            .danger(Btn::view(
                "local-skycloak-emergency-stop",
                "Stop Skycloak",
                Btn::Danger,
                false,
                |this, cx| {
                    let report = this.service.skycloak_emergency_stop("owner_stop_button");
                    this.set_skycloak_notice(
                        format!(
                            "Skycloak stopped. Authority rotated to epoch {} and held inputs unwound.",
                            report.authority_epoch
                        ),
                        cx,
                    );
                },
                cx,
            ))
            .secondary(Btn::view(
                "local-skycloak-recheck-driver",
                "Check Driver",
                Btn::Ghost,
                locked,
                |this, cx| {
                    let updated = this.service.skycloak_probe_driver();
                    this.set_skycloak_notice(updated.driver_probe.status_summary, cx);
                },
                cx,
            ))
            .render(cx);

        let mode_tone = if !snap.admission_open {
            NoticeTone::SecurityOrange
        } else if snap.mode == SkycloakMode::Act {
            NoticeTone::InfoBlue
        } else {
            NoticeTone::LiveGreen
        };

        let held_val = if snap.held_inputs.is_empty() {
            "Clear (0 held)".into()
        } else {
            format!(
                "{} active (unresolved: {})",
                snap.held_inputs.len(),
                snap.has_unresolved_held_inputs
            )
        };
        let mut posture_bar =
            ActionBar::new("local-skycloak-posture-actions").secondary(Btn::view(
                "local-skycloak-mode-guide",
                "Guide Mode (Default)",
                if snap.mode == SkycloakMode::Guide {
                    Btn::Primary
                } else {
                    Btn::Ghost
                },
                locked || snap.mode == SkycloakMode::Guide,
                |this, cx| {
                    let msg = match this.service.skycloak_set_mode(SkycloakMode::Guide, None) {
                        Ok(_) => {
                            "Switched Skycloak to Guide mode (zero synthetic desktop input).".into()
                        }
                        Err(err) => err.to_string(),
                    };
                    this.set_skycloak_notice(msg, cx);
                },
                cx,
            ));
        if !snap.admission_open {
            posture_bar = posture_bar.primary(Btn::view(
                "local-skycloak-reopen",
                "Reopen Admission",
                Btn::Primary,
                locked,
                |this, cx| {
                    let msg = match this.service.skycloak_reopen_admission() {
                        Ok(_) => "Skycloak admission reopened in Guide mode.".into(),
                        Err(err) => err.to_string(),
                    };
                    this.set_skycloak_notice(msg, cx);
                },
                cx,
            ));
        }
        let posture_actions = posture_bar.render(cx);

        let posture_card = UiSurface::card("local-skycloak-posture-card", cx)
            .child(UiSurface::section_header(
                "Controller Posture & MIT Driver Substrate",
                Some(
                    "Guide mode supervises tasks and highlights targets with zero clicks. \
                     Act mode requires an owner Target Lease and blocks protected Cloak surfaces."
                        .into(),
                ),
                cx,
            ))
            .child(
                PostureBanner::new(
                    mode_tone,
                    format!(
                        "{} Mode · Input Admission {}",
                        snap.mode.label(),
                        Format::pick(snap.admission_open, "Open", "Closed")
                    ),
                )
                .body(snap.driver_probe.status_summary.clone())
                .render(cx),
            )
            .child(MetricStrip::tuples(
                [
                    (
                        "Authority Epoch",
                        format!(
                            "Epoch {} · Sem Gen {}",
                            snap.authority_epoch, snap.semantic_generation
                        ),
                        "Rotates on Stop, lock, or posture change",
                    ),
                    (
                        "Accessibility Backend",
                        snap.driver_probe.accessibility_backend.clone(),
                        "Isolated subprocess; no blind click fallback",
                    ),
                    (
                        "Held-Input Ledger",
                        held_val,
                        "Unwinds Buttons -> Keys -> Modifiers on Stop",
                    ),
                    (
                        "State & Idempotency",
                        format!(
                            "{} observations · {} idempotency keys ({} uncertain)",
                            snap.stored_observations,
                            snap.idempotency_records,
                            snap.uncertain_controller_actions
                        ),
                        "RFC 8785 JCS Own / Join / Replay / Conflict",
                    ),
                ],
                cx,
            ))
            .child(posture_actions);

        let mut guide_card =
            UiSurface::card("local-skycloak-guide-card", cx).child(UiSurface::section_header(
                "Active Tasks, Pacing & Completion Evidence",
                Some(
                    "Pause, single-step, redirect, or stop agent turns right before each model \
                     call. Completion requires fresh tool observations."
                        .into(),
                ),
                cx,
            ));
        if snap.active_pacing_gates.is_empty() {
            guide_card = guide_card.child(UiSurface::quiet(
                "No agent turns are running right now. Start a Cloak Agent task in Chat to pause, \
                 step, or redirect live predictions here.",
                cx,
            ));
        } else {
            if let Some(inp) = redirect_input.as_ref() {
                guide_card = guide_card.child(
                    div()
                        .w_full()
                        .min_w_0()
                        .child(Input::new(inp).small().w_full()),
                );
            }
            for (idx, gate) in snap.active_pacing_gates.iter().enumerate() {
                let (tid, rgen) = (gate.thread_id.clone(), gate.run_gen);
                let is_paused = matches!(gate.state, PacingState::Paused { .. });
                let (t_p, t_s, t_r, t_x) = (tid.clone(), tid.clone(), tid.clone(), tid.clone());
                let redir_slot = redirect_input.clone();
                let controls = UiSurface::row_wrap()
                    .child(Btn::view(
                        format!("skycloak-pace-toggle-{idx}"),
                        Format::pick(is_paused, "Resume", "Pause"),
                        Btn::Primary,
                        locked,
                        move |this, cx| {
                            let res = if is_paused {
                                this.service.skycloak_resume_thread(&t_p, Some(rgen))
                            } else {
                                this.service.skycloak_pause_thread(
                                    &t_p,
                                    Some(rgen),
                                    "Owner paused in Skycloak",
                                )
                            };
                            let msg = match res {
                                Ok(_) if is_paused => "Resumed supervised task.".into(),
                                Ok(_) => "Task will pause before the next model prediction.".into(),
                                Err(err) => err.to_string(),
                            };
                            this.set_skycloak_notice(msg, cx);
                        },
                        cx,
                    ))
                    .child(Btn::view(
                        format!("skycloak-pace-step-{idx}"),
                        "Step Once",
                        Btn::Ghost,
                        locked,
                        move |this, cx| {
                            let msg = match this.service.skycloak_step_thread(&t_s, Some(rgen)) {
                                Ok(_) => {
                                    "Admitted one prediction step; will re-pause afterward.".into()
                                }
                                Err(err) => err.to_string(),
                            };
                            this.set_skycloak_notice(msg, cx);
                        },
                        cx,
                    ))
                    .child(Btn::view(
                        format!("skycloak-pace-redirect-{idx}"),
                        "Redirect",
                        Btn::Ghost,
                        locked,
                        move |this, cx| {
                            let note = read_input_trimmed(&redir_slot, cx);
                            let msg =
                                match this
                                    .service
                                    .skycloak_redirect_thread(&t_r, Some(rgen), &note)
                                {
                                    Ok(_) => "Queued owner redirect before next model call.".into(),
                                    Err(err) => err.to_string(),
                                };
                            this.set_skycloak_notice(msg, cx);
                        },
                        cx,
                    ))
                    .child(Btn::view(
                        format!("skycloak-pace-stop-{idx}"),
                        "Stop",
                        Btn::Danger,
                        locked,
                        move |this, cx| {
                            let _ = this.service.workspace_stop_thread_run(&t_x, Some(rgen));
                            this.set_skycloak_notice("Stop requested for active task.".into(), cx);
                        },
                        cx,
                    ));
                let sub = format!(
                    "{} · {} prediction(s) admitted",
                    pacing_state_label(&gate.state, gate.waiting_before_prediction),
                    gate.predictions_admitted
                );
                guide_card = guide_card.child(Row::sub(
                    format!("Task {tid} (gen {rgen})"),
                    sub,
                    controls,
                    cx,
                ));
            }
        }
        if let Some(assessment) = &snap.last_completion_assessment {
            let tone = match assessment.verdict {
                CompletionVerdict::VerifiedComplete => NoticeTone::LiveGreen,
                CompletionVerdict::IncompleteNeedsEvidence => NoticeTone::SecurityOrange,
                CompletionVerdict::BlockedByUncertainCall => NoticeTone::ErrorRed,
            };
            guide_card = guide_card.child(
                PostureBanner::new(
                    tone,
                    format!("Latest Completion Check · {}", assessment.verdict.label()),
                )
                .body(assessment.summary.clone())
                .render(cx),
            );
        }
        for (idx, uc) in snap
            .uncertain_calls
            .iter()
            .filter(|u| u.is_unresolved())
            .enumerate()
        {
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
            let btns = UiSurface::row_wrap().children(resolutions.into_iter().map(
                |(slug, lbl, kind, res)| {
                    let ucid = uc.uncertain_call_id.clone();
                    Btn::view(
                        format!("skycloak-uc-{slug}-{idx}"),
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
            guide_card = guide_card.child(Row::sub(
                format!("Uncertain tool call: {}", uc.tool_name),
                format!("{} · {}", uc.uncertain_call_id, uc.interrupted_reason),
                btns,
                cx,
            ));
        }

        let mut lite_card = UiSurface::card("local-skycloak-lite-card", cx)
            .child(UiSurface::section_header(
                "Deterministic Lite Mode & Pre-Call WAL (lite.sqlite3)",
                Some(
                    "Runs zero-LLM controller checks through the owner-only SQLite write-ahead log \
                     to verify HMAC IDs, occlusion rejection, idempotency, no-fallback semantics, \
                     and held-input unwind."
                        .into(),
                ),
                cx,
            ))
            .child(UiSurface::bar().child(Btn::view(
                "local-skycloak-run-lite",
                Format::pick(busy, "Running Lite Check…", "Run Deterministic Lite Check"),
                Btn::Primary,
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
            lite_card = lite_card
                .child(
                    PostureBanner::new(
                        tone,
                        format!(
                            "Lite Run {} · {}",
                            report.run_id,
                            Format::pick(report.passed, "All Checks Passed", "Check Failed")
                        ),
                    )
                    .body(format!("WAL: {}", report.wal_path))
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
                            .bg(cx.theme().secondary)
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
            lite_card = lite_card.child(UiSurface::selectable_text(
                "local-skycloak-wal-log",
                wal_lines.join("\n"),
                cx,
            ));
        }

        let mut page = FormPageBuilder::new("local-skycloak-wrap").standalone(
            PageHeader::new("Skycloak")
                .subtitle(
                    "Supervise live tasks, verify completion evidence, and enforce strict desktop controls.",
                )
                .right(header_actions)
                .render(cx),
            cx,
        );
        if let Some(msg) = notice {
            page = page.banner(NoticeTone::Neutral, "Skycloak Status", Some(msg.into()), cx);
        }
        if snap.startup_reconciled_lite_steps > 0 {
            page = page.banner(
                NoticeTone::SecurityOrange,
                "Startup WAL Recovery",
                Some(
                    format!(
                        "{} interrupted Lite step(s) were marked uncertain instead of replaying.",
                        snap.startup_reconciled_lite_steps
                    )
                    .into(),
                ),
                cx,
            );
        }
        page.standalone(posture_card, cx)
            .standalone(guide_card, cx)
            .standalone(lite_card, cx)
            .finish_scroll(cx)
    }
}
