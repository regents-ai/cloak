//! Non-sensitive task receipts shared by Chat and Agent Home.
use super::{DurableJob, JobState};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Display identity comes from the bound assignment, never a model-supplied title.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ChildRole {
    #[default]
    Unknown,
    Review,
    Gemini,
    Peer,
    Codex,
    Claude,
    Antigravity,
    Pi,
}

impl ChildRole {
    /// Only the registration or discovered project session supplies this identifier.
    pub fn peer(tool: &str) -> Self {
        match tool {
            "codex" => Self::Codex,
            "claude-code" | "claude" => Self::Claude,
            "agy" | "antigravity" => Self::Antigravity,
            "pi" => Self::Pi,
            _ => Self::Peer,
        }
    }

    pub fn is_peer(self) -> bool {
        matches!(
            self,
            Self::Peer | Self::Codex | Self::Claude | Self::Antigravity | Self::Pi
        )
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Unknown => "Agent",
            Self::Review => "Nanocode",
            Self::Gemini => "Gemini · Cloud",
            Self::Peer => "Project peer",
            Self::Codex => "Codex",
            Self::Claude => "Claude Code",
            Self::Antigravity => "Antigravity",
            Self::Pi => "Pi",
        }
    }
}

/// Only recorded endpoints. A peer can receive a message without executing a task.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChildActivity {
    pub id: Uuid,
    pub state: JobState,
    #[serde(default)]
    pub delivered: bool,
    #[serde(default)]
    pub role: ChildRole,
    #[serde(default)]
    pub started_ms: i64,
    #[serde(default)]
    pub updated_ms: i64,
    #[serde(default)]
    pub sent: bool,
}

impl ChildActivity {
    pub fn from_job(job: &DurableJob, role: ChildRole, sent: bool, delivered: bool) -> Self {
        Self {
            id: job.job_id,
            state: job.state,
            role,
            sent,
            delivered,
            started_ms: job.created_at.timestamp_millis(),
            updated_ms: job.updated_at.timestamp_millis(),
        }
    }

    pub fn elapsed_ms(self) -> u64 {
        self.updated_ms.saturating_sub(self.started_ms).max(0) as u64
    }

    /// Receipts can arrive out of order. A late progress update must not undo a handoff.
    pub fn supersedes(self, prev: Self, previous_elapsed_ms: u64) -> bool {
        use JobState::*;
        if prev.delivered || (prev.sent && !self.sent) {
            return false;
        }
        if prev.state.is_terminal_prunable() {
            return self.state == prev.state && self.delivered;
        }
        match (prev.state, self.state) {
            (StopRequested | StopUnconfirmed | Reconciling, Running | Queued)
            | (StopUnconfirmed, StopRequested) => false,
            (_, Queued | Running | AwaitingApproval) => {
                self.sent != prev.sent || self.delivered || self.elapsed_ms() >= previous_elapsed_ms
            }
            _ => true,
        }
    }

    pub fn awaiting_reply(self) -> bool {
        self.state == JobState::Running && self.role.is_peer() && self.sent
    }

    /// A running journal entry does not mean a message recipient is running a task.
    pub fn status(self) -> &'static str {
        use JobState::*;
        match self.state {
            Running if self.role == ChildRole::Review => "Reviewing",
            Completed if self.role == ChildRole::Review => "Returned",
            Running if self.awaiting_reply() => "Sent",
            Running if !self.sent => "Preparing",
            Running => "Working",
            Completed if self.delivered => "Passed to Quill",
            Completed if self.role.is_peer() => "Replied",
            Completed => "Ready",
            AwaitingApproval if self.sent => "Review changes",
            AwaitingApproval => "Pending approval",
            StopUnconfirmed if self.role.is_peer() && self.sent => "Can’t recall message",
            StopUnconfirmed => "Stop unconfirmed",
            Queued | Cancelled | Stopped | StopRequested | Failed => self.state.label(),
            _ => "Check status",
        }
    }

    /// For editable drafts. Calls still require the full, authorized task ID.
    pub fn short_id(self) -> String {
        self.id.simple().to_string()[..12].to_owned()
    }

    pub fn reference(self) -> String {
        format!("task #{}", self.short_id())
    }
}
