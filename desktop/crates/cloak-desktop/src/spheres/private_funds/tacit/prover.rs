//! Window-scoped controls for a single Ziren V2 block. The service owns the process.

use super::*;
use cloak_desktop_service::domains::wallet_review::starfish_prover::{
    ProverAction as Action, ProverStatus as Status,
};
use std::sync::Mutex;
use std::time::{Duration, Instant};

struct Run {
    started: Instant,
    // None signals cancellation. Only the window keeps the run alive.
    phase: Mutex<Option<&'static str>>,
}

impl Run {
    fn update(&self, phase: &'static str) -> bool {
        let mut current = self.phase.lock().unwrap_or_else(|e| e.into_inner());
        if current.is_none() {
            return false;
        }
        *current = Some(phase);
        true
    }

    fn stop(&self) {
        *self.phase.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }
}

#[derive(Clone, Default)]
pub(super) struct Prover {
    status: Option<Status>,
    run: Option<Arc<Run>>,
    error: Option<String>,
}

impl Prover {
    pub(super) fn cancel(&mut self) {
        if let Some(run) = self.run.take() {
            run.stop();
        }
    }
}

impl WorkspaceWindow {
    fn run_starfish_prover(&self, action: Action, cx: &mut Context<Self>) {
        if self.is_any_break_ui_active(cx) {
            return;
        }
        let request = with_window_state(cx, &self.window_id, |s| {
            if s.active_rail != PrivateFundsRailId::Tacit
                || s.privacy_shield_hidden
                || s.tacit.prover.run.is_some()
            {
                return None;
            }
            let run = Arc::new(Run {
                started: Instant::now(),
                phase: Mutex::new(Some("Preparing…")),
            });
            let token = Arc::downgrade(&run);
            s.tacit.prover.run = Some(run);
            s.tacit.prover.error = None;
            Some((token, s.wallet_read_scope()))
        });
        let Some((token, (ui, generation, epoch))) = request else {
            return;
        };
        cx.notify();
        let picker = (action != Action::Check).then(|| {
            cx.prompt_for_paths(PathPromptOptions {
                files: true,
                directories: false,
                multiple: false,
                prompt: Some(
                    Format::pick(action == Action::Install, "Install Prover", "Prove Block").into(),
                ),
            })
        });
        let timer = token.clone();
        cx.spawn(async move |weak, cx| {
            while timer.strong_count() > 0 {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                if weak.update(cx, |_, cx| cx.notify()).is_err() {
                    if let Some(run) = timer.upgrade() {
                        run.stop();
                    }
                    break;
                }
            }
        })
        .detach();
        let service = self.service.clone();
        cx.spawn(async move |weak, cx| {
            let selected = match picker {
                Some(picker) => picker
                    .await
                    .unwrap_or(Ok(None))
                    .map(|p| p.and_then(|mut v| v.pop())),
                None => Ok(None),
            };
            let progress = token.clone();
            let result = match selected {
                Err(_) => Err("Could not open the file picker.".into()),
                Ok(None) if action != Action::Check => Ok(None),
                Ok(path) => {
                    smol::unblock(move || {
                        service
                            .starfish_prover(
                                action,
                                path.as_deref(),
                                (generation, epoch),
                                |phase| progress.upgrade().is_some_and(|run| run.update(phase)),
                            )
                            .map(Some)
                    })
                    .await
                }
            };
            let _ = weak.update(cx, |this, cx| {
                let stale = this.pf_posture_stale(generation, epoch);
                let mut reload = false;
                this.pf_update(cx, |s| {
                    let p = &mut s.tacit.prover;
                    let Some(run) = p.run.take_if(|r| token.ptr_eq(&Arc::downgrade(r))) else {
                        return;
                    };
                    if stale || s.ui_generation != ui {
                        return;
                    }
                    reload = action == Action::Start;
                    match result {
                        Ok(Some(status)) => p.status = Some(status),
                        Ok(None) => {}
                        Err(e) => {
                            let stopped = run
                                .phase
                                .lock()
                                .unwrap_or_else(|e| e.into_inner())
                                .is_none();
                            p.error = Some(if stopped { "Stopped.".into() } else { e });
                        }
                    }
                });
                if reload {
                    this.tacit_refresh_journal(cx);
                }
            });
        })
        .detach();
    }

    pub(super) fn tacit_prover_row(
        &self,
        st: &PrivateFundsUiState,
        busy: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = &st.tacit.prover;
        let session = self.session.read(cx);
        let restricted = session.offline_session_enforced
            || session.security_profile == SecurityProfile::LocalOnly;
        let paused = session.apps_paused;
        let hidden = st.privacy_shield_hidden || session.private_locked();
        let disabled = busy || paused || hidden || self.is_any_break_ui_active(cx);
        let title = "Starfish V2 · Ziren prover";
        if let Some(run) = &p.run {
            let phase = *run.phase.lock().unwrap_or_else(|e| e.into_inner());
            let detail = format!(
                "{} · {} s",
                phase.unwrap_or("Stopping…"),
                run.started.elapsed().as_secs()
            );
            let button = self.state_button(
                "starfish-stop",
                "Stop",
                phase.is_none(),
                |s| {
                    if let Some(run) = &s.tacit.prover.run {
                        run.stop();
                    }
                },
                cx,
            );
            return Row::sub(title, detail, button, cx);
        }
        if !disabled && !restricted && p.status.is_none() && p.error.is_none() {
            super::super::shell::defer_pf(cx, |w, cx| w.run_starfish_prover(Action::Check, cx));
        }
        let (mut text, next) = match &p.status {
            _ if hidden => (
                "Unlock and show Private Funds to check this prover.".into(),
                None,
            ),
            None => ("Check for a trusted local prover.".to_owned(), None),
            Some(Status::Unavailable) => (
                "This build lacks a trusted Ziren prover hash. Installation is unavailable.".into(),
                None,
            ),
            Some(Status::Installable) => (
                "Choose Tacit’s Ziren prove_input file. Cloak checks it before installing.".into(),
                Some((Action::Install, "Install…")),
            ),
            Some(Status::Ready(detail)) => match self.service.starfish_prover_blocker() {
                Some(reason) => (format!("{detail}\n{reason}"), None),
                None => (
                    format!(
                        "{detail}\nChoose a V2 node /build JSON file. One job reserves 54 GiB. No submission."
                    ),
                    Some((Action::Start, "Start…")),
                ),
            },
        };
        if paused {
            text.push_str("\nResume Apps to use the prover.");
        } else if restricted {
            text.push_str("\nPrivate Funds actions pause in Local only and Offline Session.");
        }
        if !hidden && let Some(error) = &p.error {
            text += &format!("\n{error}");
        }
        let button = |id: &'static str, label: &'static str, action| {
            Btn::of(
                id,
                label,
                Btn::Ghost,
                disabled || restricted,
                cx.listener(move |w, _, _, cx| w.run_starfish_prover(action, cx)),
            )
        };
        let mut bar = UiSurface::bar().child(button("starfish-check", "Check", Action::Check));
        if let Some((action, label)) = next {
            bar = bar.child(button("starfish-prover-action", label, action));
        }
        Row::selectable("starfish-prover-detail", title, text, false, bar, cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[core::prelude::v1::test]
    fn teardown_stops_the_worker_even_when_a_render_snapshot_survives() {
        let run = Arc::new(Run {
            started: Instant::now(),
            phase: Mutex::new(Some("Starting…")),
        });
        let mut ui = TacitUiState::default();
        ui.prover.run = Some(run.clone());
        assert!(run.update("Running"));
        ui.teardown(false);
        assert!(ui.prover.run.is_none());
        assert!(!run.update("Stale update"));
    }
}
