//! A spoken assignment belongs to the already selected, on-device Agent project.
//! The normal Nanocode dispatcher still owns confinement, tools, review and cancellation.
use super::*;
use crate::domains::voice::{DictationSession, VoiceRevision};
use cloak_core::voice::dictation::DictationDraft;
use tokio::sync::watch;

#[derive(Clone, PartialEq, Eq)]
pub struct VoiceProject {
    pub thread_id: String,
    thread_generation: u64,
    grant_id: String,
    grant_generation: u64,
    policy: u64,
    service: u64,
}

pub struct VoiceAssignment {
    project: VoiceProject,
    run: u64,
    input: watch::Receiver<DictationDraft>,
    revision: VoiceRevision,
}

impl VoiceProject {
    pub fn asks_for_review(words: &str) -> bool {
        !Self::mentions_peer(words)
            && [
                "second opinion",
                "independent review",
                "another opinion",
                "segunda opinión",
            ]
            .iter()
            .any(|phrase| words.contains(phrase))
            && ![
                "no second",
                "don't",
                "do not",
                "without",
                "sin una",
                "no pidas",
            ]
            .iter()
            .any(|phrase| words.contains(phrase))
    }

    pub fn mentions_peer(words: &str) -> bool {
        let phrase = format!(" {words} ");
        [
            " claude ",
            " gemini ",
            " antigravity ",
            " codex ",
            " external agent ",
        ]
        .iter()
        .any(|name| phrase.contains(name))
    }

    fn selected(g: &ServiceInner) -> Option<Self> {
        let ws = &g.workspace_agent;
        let t = ws.active_thread()?;
        let grant = ws.project_grant(t)?;
        let profile = wire_to_profile(&g.meta.security_profile);
        if g.meta.locked
            || grant.revoked
            || t.effective_route_id() != "local"
            || !(g.meta.offline_session_enforced || profile == SecurityProfile::LocalOnly)
            || !t.allows_local_tools(ChatMode::Agent, profile, g.meta.offline_session_enforced)
            || ws.gate_store.is_tombstoned(&t.id)
        {
            return None;
        }
        Some(Self {
            thread_id: t.id.clone(),
            thread_generation: t.thread_generation,
            grant_id: grant.id.clone(),
            grant_generation: grant.generation,
            policy: g.meta.policy_epoch,
            service: g.meta.service_generation,
        })
    }

    pub fn thread(&self, service: &DesktopService) -> Option<Arc<ConversationThread>> {
        let g = service.lock_inner();
        if Self::selected(&g).as_ref() != Some(self) {
            return None;
        }
        g.workspace_agent.thread_arc(&self.thread_id).cloned()
    }

    pub fn assignment(
        &self,
        service: &DesktopService,
        mic: &DictationSession,
    ) -> Option<VoiceAssignment> {
        let t = self.thread(service)?;
        Some(VoiceAssignment {
            project: self.clone(),
            run: t.active_run_generation,
            input: mic.voice_input(service)?.clone(),
            revision: mic.voice_revision()?,
        })
    }
}

impl VoiceAssignment {
    // Recheck after model preparation and journal writes, just like a typed turn.
    pub(super) fn current(&self, g: &ServiceInner) -> bool {
        let Some(t) = g.workspace_agent.active_thread() else {
            return false;
        };
        if self.input.has_changed().is_err() {
            return false;
        }
        let input = self.input.borrow();
        VoiceProject::selected(g).as_ref() == Some(&self.project)
            && input.result.is_none()
            && input.revision == self.revision
            && input.text.is_empty()
            && input.speech_pending.is_none()
            && t.active_run_generation == self.run
            && !t.has_pending_work()
            && t.draft.is_empty()
            && t.attachments.is_empty()
            && !t.preparing_files
            && t.staged_patch.is_none()
            && t.pending_route_switch.is_none()
            && t.save.partial_turn.is_none()
            && t.save.in_flight_turn.is_none()
    }

    pub fn start(self, service: &DesktopService, request: &str) -> Result<u64, ServiceError> {
        match service.execute_turn_with_local_context(
            &self.project.thread_id,
            request,
            None,
            None,
            None,
            Some(&self),
        )? {
            TurnSubmissionOutcome::Dispatched { run_gen, .. } => Ok(run_gen),
            _ => Err(ServiceError::ExecutionBlocked(
                "Check the project in Quill.".into(),
            )),
        }
    }
}

impl DesktopService {
    /// Describe the same local tools the next turn can discover. Never launch an integration.
    pub fn voice_tools(&self, thread_id: &str) -> crate::domains::external_mcp::WorkspaceMcpTools {
        let mode = self
            .lock_inner()
            .workspace_agent
            .thread_by_id(thread_id)
            .map(|t| t.mode);
        let Some(mode) = mode else {
            return Default::default();
        };
        self.workspace_mcp_tools(Some(crate::domains::external_mcp::LocalAskMcp {
            voice: true,
            mode,
            thread_id,
            run: None,
        }))
    }

    pub fn voice_project(&self) -> Option<VoiceProject> {
        VoiceProject::selected(&self.lock_inner())
    }
}
