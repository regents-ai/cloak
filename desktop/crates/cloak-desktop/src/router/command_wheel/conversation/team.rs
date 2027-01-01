//! Local assignments use Quill's existing project, worker, task journal and review flow.
use super::*;
use cloak_core::agent_home::{ChildRole, JobState};
use cloak_core::skycloak::guide::PacingState;
use cloak_desktop_service::DesktopService;
use cloak_desktop_service::domains::workspace_agent::{
    ConversationThread, VoiceProject, WorkTraceStepKind,
};

pub(in crate::router::command_wheel) struct ProjectRun {
    scope: VoiceProject,
    generation: u64,
    pub(super) worker: Option<VoiceTask>,
    announced: String,
}

impl ProjectRun {
    pub(super) fn new(scope: VoiceProject, generation: u64, worker: Option<VoiceTask>) -> Self {
        Self {
            scope,
            generation,
            worker,
            announced: String::new(),
        }
    }

    fn current(&self, service: &DesktopService) -> Option<std::sync::Arc<ConversationThread>> {
        self.scope
            .thread(service)
            .filter(|t| t.active_run_generation == self.generation)
    }
}

fn progress(service: &DesktopService, t: &ConversationThread) -> String {
    use AgentRunState::*;
    if matches!(t.run_state, Running { .. } | Preparing)
        && let Some(gate) = service.skycloak_thread_pacing(&t.id, t.active_run_generation)
        && matches!(gate.state, PacingState::Paused { .. })
    {
        return if gate.waiting_before_prediction {
            "Paused."
        } else {
            "Pausing after this step."
        }
        .into();
    }
    let response = t.messages.last().filter(|m| m.role == "assistant");
    let trace = response.and_then(|m| t.work_traces.get(&m.id));
    let latest = trace.and_then(|trace| {
        trace
            .steps
            .iter()
            .filter_map(|step| match step.kind {
                WorkTraceStepKind::Child(child) => Some(child),
                _ => None,
            })
            .max_by_key(|child| child.updated_ms)
    });
    match &t.run_state {
        AwaitingApproval { .. } | ReviewReady => "Ready for your review in Quill.".into(),
        NeedsReview { .. } | Reconciling { .. } => {
            "Check the task in Quill before continuing.".into()
        }
        Stopping => "Stopping the task.".into(),
        Stopped => "Task stopped.".into(),
        Applying => "Applying reviewed changes.".into(),
        Running { .. } | Preparing => match latest {
            Some(child) => format!("{}. {}.", child.role.label(), child.status()),
            None => "Nanocode is working on your project.".into(),
        },
        Ready if t.messages.is_empty() => "No task has started in this project.".into(),
        Ready | Verified { .. } => {
            let Some(message) = response.filter(|m| !m.streaming && m.completion_status.is_none())
            else {
                return "Check the task result in Quill.".into();
            };
            let request = t
                .messages
                .iter()
                .rev()
                .find(|m| m.role == "user")
                .map(|m| speech_words(&m.content, false))
                .unwrap_or_default();
            let reviewed = trace.is_some_and(|trace| {
                trace.steps.iter().any(|step| {
                    matches!(step.kind, WorkTraceStepKind::Child(c)
                    if c.role == ChildRole::Review && c.state == JobState::Completed)
                })
            });
            // A model's assertion of agreement is not a receipt.
            if VoiceProject::mentions_peer(&request) {
                return if reviewed {
                    "A local review finished. No external agent was contacted by voice."
                } else {
                    "No external agent was contacted by voice. Check the local result in Quill."
                }
                .into();
            }
            let (answer, review) = if reviewed {
                message
                    .content
                    .rsplit_once("\n\nLocal review: ")
                    .unwrap_or((message.content.as_str(), ""))
            } else {
                (message.content.as_str(), "")
            };
            let spoken = spoken_text_from_markdown(answer);
            let first = VoiceSpeechStream::first_sentence(&spoken)
                .unwrap_or(&spoken)
                .trim();
            if first.is_empty()
                || first.chars().count() > 300
                || !cloak_core::privacy_shield::PrivacyShield::detect_secrets(first).is_empty()
                || first.contains(['/', '\\'])
            {
                "Nanocode returned a result. Open Quill to review it.".into()
            } else if reviewed {
                let verdict = match speech_words(review, false).split_whitespace().next() {
                    Some("agree") => "The local reviewer agrees.",
                    Some("disagree") => "The local reviewer disagrees. Check Quill.",
                    _ => "A local review finished. Check Quill.",
                };
                format!("Nanocode reports, {first} {verdict}")
            } else if VoiceProject::asks_for_review(&request) {
                if !trace.is_some_and(|t| t.steps.iter().any(|s| s.tool_name == "read_file")) {
                    "Which file should Nanocode read? Include the file name in your request.".into()
                } else {
                    "I couldn't verify a second opinion. Check the result in Quill.".into()
                }
            } else {
                format!("Nanocode reports, {first}")
            }
        }
    }
}

fn project_request(words: &str) -> bool {
    let words = words.strip_prefix("please ").unwrap_or(words);
    ["have ", "ask ", "tell ", "let ", "pide a ", "pídele a "]
        .into_iter()
        .find_map(|verb| words.strip_prefix(verb))
        .is_some_and(|rest| {
            ["nanocode ", "nano code ", "the team ", "el equipo "]
                .iter()
                .any(|name| rest.starts_with(name))
        })
}

fn access_question(words: &str) -> bool {
    let mut parts = words.split_whitespace();
    matches!(
        parts.next(),
        Some("what" | "which" | "list" | "show" | "describe" | "qué" | "que" | "cuáles")
    ) && parts.any(|w| {
        matches!(
            w,
            "tools"
                | "integrations"
                | "permissions"
                | "connectors"
                | "herramientas"
                | "integraciones"
                | "permisos"
        )
    }) && !words.contains("should")
        && !words.contains("recommend")
}

fn status_question(words: &str) -> bool {
    matches!(
        words,
        "team status"
            | "task status"
            | "what is the team doing"
            | "how is the task going"
            | "what is nanocode doing"
            | "estado de la tarea"
    )
}

impl WorkspaceWindow {
    pub(super) fn voice_notice(&mut self, text: &str, cx: &mut Context<Self>) {
        let id = ShellOverlayGlobal::mutate(&self.window_id, cx, |st| {
            let call = st.call.as_mut()?;
            call.notice = true;
            call.last_cue = None;
            st.quick_bar.model.draft.clear();
            st.quick_bar.last_status = Some(text.into());
            call.cue_id()
        });
        if let Some(id) = id {
            self.read_voice_reply(&id, text, cx);
        }
    }

    fn describe_access(&self, st: &ShellOverlayWindowState, apps_paused: bool) -> String {
        let project = st
            .call
            .as_ref()
            .and_then(|c| c.project.as_ref())
            .filter(|p| p.thread(&self.service).is_some());
        let es = st.quick_bar.spanish();
        let mut answer = if let Some(p) = project {
            let names = self.service.workspace_worker_tools(&p.thread_id);
            if names.contains(&"delegate_subtask") && names.contains(&"read_file") {
                Format::pick(es, "Nanocode puede leer este proyecto y pedir una revisión local. Tú apruebas los cambios.",
                    "Nanocode can read this project and request a local review. You approve changes.")
            } else {
                Format::pick(es, "Revisa el proyecto en Quill.", "Check project access in Quill.")
            }
        } else {
            Format::pick(es, "Puedo señalar controles. No hay un proyecto autorizado para esta llamada.",
                "I can point to controls. This call has no authorized project.")
        }.to_owned();
        if apps_paused {
            answer.push_str(Format::pick(
                es,
                " Las apps están en pausa.",
                " Connected apps are paused.",
            ));
            return answer;
        }
        let Some(id) = project
            .map(|p| &p.thread_id)
            .or(st.quick_bar.last_sent_thread_id.as_ref())
        else {
            answer.push_str(Format::pick(
                es,
                " Consulta las integraciones en MCP Hub.",
                " Check integrations in MCP Hub.",
            ));
            return answer;
        };
        let list = self.service.voice_tools(id);
        if list.store_unavailable {
            answer.push_str(Format::pick(
                es,
                " No pude verificar las herramientas.",
                " I couldn't check tool access.",
            ));
        } else if list.tools.is_empty() {
            answer.push_str(Format::pick(
                es,
                " No hay herramientas de apps disponibles.",
                " No connected tools are available here.",
            ));
        } else {
            let labels: Vec<_> = list
                .tools
                .iter()
                .filter_map(|tool| {
                    let name = &tool.tool_name;
                    (name.len() <= 36
                        && name
                            .chars()
                            .all(|c| c.is_alphanumeric() || matches!(c, '_' | '-')))
                    .then(|| name.replace(['_', '-'], " "))
                })
                .take(3)
                .collect();
            let n = list.tools.len();
            let servers = list.server_count;
            let intro = if es {
                format!(
                    " Puedo usar {n} herramientas de solo lectura en {servers} integraciones locales."
                )
            } else {
                format!(" I can use {n} read-only tools across {servers} local integrations.")
            };
            answer.push_str(&intro);
            if !labels.is_empty() {
                answer.push_str(&format!(" {}.", labels.join(", ")));
            }
        }
        answer
    }

    pub(super) fn team_request(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(st) = self.shell_overlay_state(cx) else {
            return false;
        };
        let Some(call) = &st.call else { return false };
        let raw = st.quick_bar.model.draft.trim();
        let words = speech_words(raw, false);
        if access_question(&words) {
            let answer = self.describe_access(st, self.session.read(cx).apps_paused);
            self.voice_notice(&answer, cx);
            return true;
        }
        let status = status_question(&words);
        if !status && !project_request(&words) {
            return false;
        }
        let Some(scope) = call
            .project
            .clone()
            .filter(|p| p.thread(&self.service).is_some())
        else {
            self.voice_notice(
                "Choose an Agent project in Quill and start voice in Local only mode.",
                cx,
            );
            return true;
        };
        let Some(thread) = scope.thread(&self.service) else {
            return true;
        };
        if status {
            self.voice_notice(&progress(&self.service, &thread), cx);
            return true;
        }
        if !window.is_window_active()
            || thread.has_pending_work()
            || !thread.draft.is_empty()
            || !thread.attachments.is_empty()
            || thread.staged_patch.is_some()
            || st.quick_bar.attached_selection.is_some()
        {
            self.voice_notice(
                "Review the open project in Quill first. Nothing was sent.",
                cx,
            );
            return true;
        }
        let Some(assignment) = scope.assignment(&self.service, &call.mic) else {
            return true;
        };
        let revision = call.revision();
        let peer = VoiceProject::mentions_peer(&words);
        let prompt = raw.to_owned();
        let service = self.service.clone();
        self.set_voice_turn(Turn::Assigning, cx);
        // A newer utterance can replace a request while the runtime is starting.
        cx.spawn_in(window, async move |weak, cx| {
            let local = service.clone();
            let result = cx.background_executor().spawn(async move {
                assignment.start(&local, &prompt)
            }).await;
            let accepted = weak.update_in(cx, |this, _, cx| {
                let current = this.shell_overlay_state(cx).and_then(|s| s.call.as_ref());
                if !current.is_some_and(|c| c.turn == Turn::Assigning && c.revision() == revision) {
                    return false;
                }
                let Ok(generation) = result else {
                    this.voice_notice("I couldn’t start Nanocode. Check the local model and project in Quill.", cx);
                    return true;
                };
                ShellOverlayGlobal::mutate(&this.window_id, cx, |st| {
                    if let Some(call) = &mut st.call {
                        call.task = Some(VoiceTarget::Project(ProjectRun::new(scope.clone(),generation,None)));
                    }
                });
                this.voice_notice(if peer {
                    "Nanocode started locally. Review any external handoff yourself in Team. No message was sent."
                } else { "I started Nanocode." }, cx);
                true
            }).unwrap_or(false);
            if !accepted && let Ok(generation) = result {
                let _ = service.workspace_stop_thread_run(&scope.thread_id, Some(generation));
            }
        }).detach();
        true
    }

    pub(super) fn project_tick(&mut self, speech: bool, cx: &mut Context<Self>) {
        let service = self.service.clone();
        let apps_paused = self.session.read(cx).apps_paused;
        let notice = ShellOverlayGlobal::mutate(&self.window_id, cx, |st| {
            let call = st.call.as_mut()?;
            let Some(VoiceTarget::Project(run)) = &mut call.task else {
                return None;
            };
            let Some(thread) = run.current(&service) else {
                call.task = None;
                return Some("Project changed. Voice guidance ended.".into());
            };
            if !thread.run_state.is_active() {
                // Don't convert a correction spoken at completion into a new Ask.
                if call.turn != Turn::Ready && (speech || !st.quick_bar.model.draft.is_empty()) {
                    return None;
                }
                call.task = None;
                if call.turn == Turn::Ready
                    && !status_question(&speech_words(&st.quick_bar.model.draft, false))
                {
                    return Some("The task already ended. Your direction wasn't applied.".into());
                }
                return Some(progress(&service, &thread));
            }
            let id = &run.scope.thread_id;
            if run.worker.is_none() {
                run.worker = service.guide_by_voice(id, run.generation);
            }
            let draft = st.quick_bar.model.draft.trim();
            let ready = call.turn == Turn::Ready;
            if !speech && !ready {
                if call.turn == Turn::Listening && draft.is_empty() {
                    let status = progress(&service, &thread);
                    if run.announced != status {
                        let first = run.announced.is_empty();
                        run.announced = status.clone();
                        if !first {
                            return Some(status);
                        }
                    }
                }
                return None;
            }
            let words = speech_words(draft, false);
            if ready
                && matches!(
                    words.as_str(),
                    "stop"
                        | "stop task"
                        | "cancel"
                        | "cancel task"
                        | "cancel that"
                        | "stop the task"
                        | "cancel the task"
                        | "detente"
                        | "cancela"
                )
            {
                let stop = service.workspace_stop_thread_run(id, Some(run.generation));
                call.task = None;
                return Some(
                    if stop.is_ok() {
                        "Stop requested."
                    } else {
                        "Check whether the task stopped in Quill."
                    }
                    .into(),
                );
            }
            let Some(task) = &run.worker else {
                if ready && voice_command(draft).is_some() {
                    let _ = service.workspace_stop_thread_run(id, Some(run.generation));
                    call.task = None;
                    return Some("I asked Nanocode to stop before starting.".into());
                }
                return None;
            };
            if !task.is_current(&service) {
                call.task = None;
                return Some("Voice guidance ended. Check the task in Quill.".into());
            }
            if !ready {
                task.update(&service, None);
                return None;
            }
            if status_question(&words) || access_question(&words) {
                task.finish_question();
                return Some(if status_question(&words) {
                    progress(&service, &thread)
                } else {
                    self.describe_access(st, apps_paused)
                });
            }
            if matches!(
                words.as_str(),
                "resume" | "continue" | "resume the task" | "continúa"
            ) {
                task.finish_question();
                let ok = service
                    .skycloak_resume_thread(id, Some(run.generation))
                    .is_ok();
                return Some(
                    if ok {
                        "Resumed."
                    } else {
                        "Check the task in Quill."
                    }
                    .into(),
                );
            }
            if voice_command(draft).is_some() {
                task.pause();
                return Some(progress(&service, &thread));
            }
            if VoiceProject::mentions_peer(&words) {
                task.pause();
                return Some("Paused. Review external handoffs in Quill.".into());
            }
            if draft.chars().count() > 1024 || !task.update(&service, Some(draft)) {
                task.pause();
                return Some("Direction not applied. Review the task in Quill.".into());
            }
            st.quick_bar.last_status = Some(std::mem::take(&mut st.quick_bar.model.draft));
            call.turn = Turn::Listening;
            None
        });
        if let Some(text) = notice {
            self.clear_cue(cx);
            self.voice_notice(&text, cx);
        }
    }
}
