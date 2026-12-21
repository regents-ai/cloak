//! Cross-platform GPUI Skycloak workspace (`Local -> Skycloak`, zero Swift).
//!
//! Surfaces:
//! - Phase 1 Guide Spine: live `before_prediction` Pause / Step / Redirect / Stop controls,
//!   evidence-gated completion verdict, and per-call uncertain tool call reconciliation.
//! - Phase 2 Computer Controller: HMAC authority epoch, `StrictReconciler`, `HeldInputLedger`,
//!   MIT `cua-driver` probe, Always-Reachable Stop, and deterministic zero-LLM `Lite` WAL checks.

use crate::spheres::local::content_tools::read_input_trimmed;
use crate::spheres::local::registry::{adaptive_row, local_page_shell};
use crate::spheres::local::state::{ensure_local_inputs, local_ui_entity};
use crate::workspace::WorkspaceWindow;
use cloak_core::skycloak::{
    CompletionVerdict, LiteStepStatus, PacingState, SkycloakMode, UncertainCallResolution,
};
use cloak_ui_kit::{
    Btn, NoticeTone, act_btn, banner, btn, metrics_rows, page_header, quiet_value, section_card,
    selectable_text, wrap_bar,
};
use gpui_kit::component::{ActiveTheme as _, Sizable as _, h_flex, input::Input, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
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
        let service = self.service.clone();
        let win_id = self.window_id.clone();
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
                                    if r.passed {
                                        "all checks passed"
                                    } else {
                                        "check failed"
                                    }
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
        let busy = ui.skycloak_busy;
        let notice = ui.skycloak_notice.clone();
        let redirect_input = ui.skycloak_redirect_input.clone();

        let header_actions = h_flex()
            .gap_1p5()
            .flex_wrap()
            .child(act_btn(
                "local-skycloak-emergency-stop",
                "Stop Skycloak",
                Btn::Danger,
                cx.listener(|this, _, _, cx| {
                    let report = this.service.skycloak_emergency_stop("owner_stop_button");
                    this.update_local_ui(cx, |st| {
                        st.skycloak_notice = Some(format!(
                            "Skycloak stopped. Authority rotated to epoch {} and held inputs unwound.",
                            report.authority_epoch
                        ));
                    });
                }),
            ))
            .child(btn(
                "local-skycloak-recheck-driver",
                "Check Driver",
                Btn::Ghost,
                locked,
                cx.listener(|this, _, _, cx| {
                    let updated = this.service.skycloak_probe_driver();
                    this.update_local_ui(cx, |st| {
                        st.skycloak_notice = Some(updated.driver_probe.status_summary);
                    });
                }),
            ))
            .into_any_element();

        let mode_tone = if !snap.admission_open {
            NoticeTone::SecurityOrange
        } else if snap.mode == SkycloakMode::Act {
            NoticeTone::InfoBlue
        } else {
            NoticeTone::LiveGreen
        };

        let mut shell = local_page_shell("local-skycloak-scroll").child(page_header(
            "Skycloak",
            Some(
                "Supervise live tasks, verify completion evidence, and enforce strict desktop controls."
                    .into(),
            ),
            Some(header_actions),
            cx,
        ));

        if let Some(msg) = notice {
            shell = shell.child(banner(NoticeTone::Neutral, "Skycloak Status", msg, cx));
        }
        if snap.startup_reconciled_lite_steps > 0 {
            shell = shell.child(banner(
                NoticeTone::SecurityOrange,
                "Startup WAL Recovery",
                format!(
                    "{} interrupted Lite step(s) were marked uncertain instead of replaying.",
                    snap.startup_reconciled_lite_steps
                ),
                cx,
            ));
        }

        // Card 1: Supervision Posture & Driver Substrate
        let posture_actions = wrap_bar()
            .child(btn(
                "local-skycloak-mode-guide",
                "Guide Mode (Default)",
                if snap.mode == SkycloakMode::Guide {
                    Btn::Primary
                } else {
                    Btn::Ghost
                },
                locked || snap.mode == SkycloakMode::Guide,
                cx.listener(|this, _, _, cx| {
                    let res = this.service.skycloak_set_mode(SkycloakMode::Guide, None);
                    this.update_local_ui(cx, |st| {
                        st.skycloak_notice = Some(match res {
                            Ok(_) => {
                                "Switched Skycloak to Guide mode (zero synthetic desktop input)."
                                    .into()
                            }
                            Err(err) => err.to_string(),
                        });
                    });
                }),
            ))
            .when(!snap.admission_open, |row| {
                row.child(btn(
                    "local-skycloak-reopen",
                    "Reopen Admission",
                    Btn::Primary,
                    locked,
                    cx.listener(|this, _, _, cx| {
                        let res = this.service.skycloak_reopen_admission();
                        this.update_local_ui(cx, |st| {
                            st.skycloak_notice = Some(match res {
                                Ok(_) => "Skycloak admission reopened in Guide mode.".into(),
                                Err(err) => err.to_string(),
                            });
                        });
                    }),
                ))
            });

        let posture_card = section_card(
            "local-skycloak-posture-card",
            "Controller Posture & MIT Driver Substrate",
            Some(
                "Guide mode supervises tasks and highlights targets with zero clicks. Act mode requires an owner Target Lease and blocks protected Cloak surfaces."
                    .into(),
            ),
            cx,
        )
        .child(banner(
            mode_tone,
            format!(
                "{} Mode · Input Admission {}",
                snap.mode.label(),
                if snap.admission_open { "Open" } else { "Closed" }
            ),
            snap.driver_probe.status_summary.clone(),
            cx,
        ))
        .child(metrics_rows(
            [
                (
                    "Authority Epoch",
                    format!("Epoch {} · Sem Gen {}", snap.authority_epoch, snap.semantic_generation),
                    "Rotates on Stop, lock, or posture change",
                ),
                (
                    "Accessibility Backend",
                    snap.driver_probe.accessibility_backend.clone(),
                    "Isolated subprocess; no blind click fallback",
                ),
                (
                    "Held-Input Ledger",
                    if snap.held_inputs.is_empty() {
                        "Clear (0 held)".into()
                    } else {
                        format!(
                            "{} active (unresolved: {})",
                            snap.held_inputs.len(),
                            snap.has_unresolved_held_inputs
                        )
                    },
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

        shell = shell.child(posture_card);

        // Card 2: Phase 1 Skycloak Guide — Active Pacing, Uncertain Calls & Completion Evidence
        let mut guide_card = section_card(
            "local-skycloak-guide-card",
            "Active Tasks, Pacing & Completion Evidence",
            Some(
                "Pause, single-step, redirect, or stop agent turns right before each model call. Completion requires fresh tool observations."
                    .into(),
            ),
            cx,
        );

        if snap.active_pacing_gates.is_empty() {
            guide_card = guide_card.child(quiet_value(
                "No agent turns are running right now. Start a Cloak Agent task in Chat to pause, step, or redirect live predictions here.",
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
                let tid_pause = gate.thread_id.clone();
                let tid_step = gate.thread_id.clone();
                let tid_redir = gate.thread_id.clone();
                let tid_stop = gate.thread_id.clone();
                let rgen = gate.run_gen;
                let is_paused = matches!(gate.state, PacingState::Paused { .. });
                let redir_slot = redirect_input.clone();

                let controls = wrap_bar()
                    .child(btn(
                        format!("skycloak-pace-toggle-{idx}"),
                        if is_paused { "Resume" } else { "Pause" },
                        Btn::Primary,
                        locked,
                        cx.listener(move |this, _, _, cx| {
                            let res = if is_paused {
                                this.service.skycloak_resume_thread(&tid_pause, Some(rgen))
                            } else {
                                this.service.skycloak_pause_thread(
                                    &tid_pause,
                                    Some(rgen),
                                    "Owner paused in Skycloak",
                                )
                            };
                            this.update_local_ui(cx, |st| {
                                st.skycloak_notice = Some(match res {
                                    Ok(_) if is_paused => "Resumed supervised task.".into(),
                                    Ok(_) => {
                                        "Task will pause before the next model prediction.".into()
                                    }
                                    Err(err) => err.to_string(),
                                });
                            });
                        }),
                    ))
                    .child(btn(
                        format!("skycloak-pace-step-{idx}"),
                        "Step Once",
                        Btn::Ghost,
                        locked,
                        cx.listener(move |this, _, _, cx| {
                            let res = this.service.skycloak_step_thread(&tid_step, Some(rgen));
                            this.update_local_ui(cx, |st| {
                                st.skycloak_notice = Some(match res {
                                    Ok(_) => {
                                        "Admitted one prediction step; will re-pause afterward."
                                            .into()
                                    }
                                    Err(err) => err.to_string(),
                                });
                            });
                        }),
                    ))
                    .child(btn(
                        format!("skycloak-pace-redirect-{idx}"),
                        "Redirect",
                        Btn::Ghost,
                        locked,
                        cx.listener(move |this, _, _, cx| {
                            let note = read_input_trimmed(&redir_slot, cx);
                            let res = this.service.skycloak_redirect_thread(
                                &tid_redir,
                                Some(rgen),
                                &note,
                            );
                            this.update_local_ui(cx, |st| {
                                st.skycloak_notice = Some(match res {
                                    Ok(_) => "Queued owner redirect before next model call.".into(),
                                    Err(err) => err.to_string(),
                                });
                            });
                        }),
                    ))
                    .child(btn(
                        format!("skycloak-pace-stop-{idx}"),
                        "Stop",
                        Btn::Danger,
                        locked,
                        cx.listener(move |this, _, _, cx| {
                            let _ = this
                                .service
                                .workspace_stop_thread_run(&tid_stop, Some(rgen));
                            this.update_local_ui(cx, |st| {
                                st.skycloak_notice = Some("Stop requested for active task.".into());
                            });
                        }),
                    ));

                let subtitle = format!(
                    "{} · {} prediction(s) admitted",
                    pacing_state_label(&gate.state, gate.waiting_before_prediction),
                    gate.predictions_admitted
                );
                guide_card = guide_card.child(adaptive_row(
                    format!("Task {} (gen {})", gate.thread_id, gate.run_gen),
                    Some(subtitle.into()),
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
            guide_card = guide_card.child(banner(
                tone,
                format!("Latest Completion Check · {}", assessment.verdict.label()),
                assessment.summary.clone(),
                cx,
            ));
        }

        let unresolved: Vec<_> = snap
            .uncertain_calls
            .iter()
            .filter(|u| u.is_unresolved())
            .collect();
        if !unresolved.is_empty() {
            for (idx, uc) in unresolved.iter().enumerate() {
                let id_applied = uc.uncertain_call_id.clone();
                let id_not = uc.uncertain_call_id.clone();
                let id_manual = uc.uncertain_call_id.clone();
                let btns = wrap_bar()
                    .child(btn(
                        format!("skycloak-uc-applied-{idx}"),
                        "Applied",
                        Btn::Primary,
                        locked,
                        cx.listener(move |this, _, _, cx| {
                            let _ = this.service.skycloak_reconcile_uncertain_call(
                                &id_applied,
                                UncertainCallResolution::ConfirmedApplied,
                            );
                            cx.notify();
                        }),
                    ))
                    .child(btn(
                        format!("skycloak-uc-not-{idx}"),
                        "Not Applied",
                        Btn::Ghost,
                        locked,
                        cx.listener(move |this, _, _, cx| {
                            let _ = this.service.skycloak_reconcile_uncertain_call(
                                &id_not,
                                UncertainCallResolution::ConfirmedNotApplied,
                            );
                            cx.notify();
                        }),
                    ))
                    .child(btn(
                        format!("skycloak-uc-manual-{idx}"),
                        "Checked",
                        Btn::Ghost,
                        locked,
                        cx.listener(move |this, _, _, cx| {
                            let _ = this.service.skycloak_reconcile_uncertain_call(
                                &id_manual,
                                UncertainCallResolution::DismissedAfterManualCheck,
                            );
                            cx.notify();
                        }),
                    ));
                guide_card = guide_card.child(adaptive_row(
                    format!("Uncertain tool call: {}", uc.tool_name),
                    Some(format!("{} · {}", uc.uncertain_call_id, uc.interrupted_reason).into()),
                    btns,
                    cx,
                ));
            }
        }

        shell = shell.child(guide_card);

        // Card 3: Model-Free Deterministic Lite Verification + Pre-Call WAL
        let mut lite_card = section_card(
            "local-skycloak-lite-card",
            "Deterministic Lite Mode & Pre-Call WAL (lite.sqlite3)",
            Some(
                "Runs zero-LLM controller checks through the owner-only SQLite write-ahead log to verify HMAC IDs, occlusion rejection, idempotency, no-fallback semantics, and held-input unwind."
                    .into(),
            ),
            cx,
        )
        .child(wrap_bar().child(btn(
            "local-skycloak-run-lite",
            if busy {
                "Running Lite Check…"
            } else {
                "Run Deterministic Lite Check"
            },
            Btn::Primary,
            locked || busy,
            cx.listener(|this, _, _, cx| this.run_skycloak_lite_check_async(cx)),
        )));

        if let Some(report) = &snap.last_lite_report {
            lite_card = lite_card.child(banner(
                if report.passed {
                    NoticeTone::LiveGreen
                } else {
                    NoticeTone::ErrorRed
                },
                format!(
                    "Lite Run {} · {}",
                    report.run_id,
                    if report.passed {
                        "All Checks Passed"
                    } else {
                        "Check Failed"
                    }
                ),
                format!("WAL: {}", report.wal_path),
                cx,
            ));
            for (idx, (label, passed, detail)) in report.checks.iter().enumerate() {
                let status = if *passed { "PASS" } else { "FAIL" };
                lite_card = lite_card.child(
                    v_flex()
                        .id(format!("skycloak-lite-check-{idx}"))
                        .w_full()
                        .min_w_0()
                        .px_2p5()
                        .py_1p5()
                        .rounded(px(8.))
                        .bg(cx.theme().secondary)
                        .child(selectable_text(
                            format!("skycloak-lite-check-text-{idx}"),
                            format!("[{status}] {label}: {detail}"),
                            cx,
                        )),
                );
            }
        }

        if !snap.recent_lite_wal.is_empty() {
            let wal_lines: Vec<String> = snap
                .recent_lite_wal
                .iter()
                .take(if narrow_320 { 4 } else { 8 })
                .map(|r| {
                    format!(
                        "#{} [{}] {} ({}) — {}",
                        r.seq,
                        wal_status_label(r.status),
                        r.step_id,
                        r.kind,
                        if r.detail.is_empty() {
                            &r.description
                        } else {
                            &r.detail
                        }
                    )
                })
                .collect();
            lite_card = lite_card.child(selectable_text(
                "local-skycloak-wal-log",
                wal_lines.join("\n"),
                cx,
            ));
        }

        shell.child(lite_card)
    }
}
