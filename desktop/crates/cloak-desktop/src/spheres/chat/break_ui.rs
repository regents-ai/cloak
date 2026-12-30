//! Chat & Agent view projection and dev-only `/break-ui` fixtures (feature-gated).

use cloak_desktop_service::{
    ConversationThread, StagedPatch, ThreadSidebarSummary, WorkspaceMessage,
};
use cloak_ui_kit::BreakUiMode;
use std::sync::Arc;

#[derive(Debug, Clone)]
pub(crate) struct ChatRenderData {
    pub thread_key: String,
    pub thread_summaries: Vec<ThreadSidebarSummary>,
    pub active_thread: Option<Arc<ConversationThread>>,
    pub virtual_message_count: usize,
    pub is_huge_virtual_10k: bool,
    pub huge_patch_override: Option<StagedPatch>,
}

#[cfg(not(any(debug_assertions, feature = "fixture-pilot")))]
pub(crate) fn synth_huge_message(i: usize) -> WorkspaceMessage {
    WorkspaceMessage {
        id: (i as u64) + 1,
        role: if i.is_multiple_of(2) {
            "user"
        } else {
            "assistant"
        }
        .into(),
        content: String::new(),
        mode: cloak_desktop_service::ChatMode::Ask,
        citations: Vec::new(),
        streaming: false,
        created_at: String::new(),
        completion_status: None,
    }
}

#[cfg(not(any(debug_assertions, feature = "fixture-pilot")))]
pub(crate) fn build_worst_case_data(
    _: Option<&Arc<ConversationThread>>,
    _: BreakUiMode,
) -> Option<ChatRenderData> {
    None
}

#[cfg(any(debug_assertions, feature = "fixture-pilot"))]
mod fixtures {
    use super::*;
    use cloak_desktop_service::{
        AgentRunState, ChatMode, GuestCheckState, StagedFileEdit, StagedFileStatus,
        ToolChronologyItem, TurnPreferenceAudit, build_unified_diff,
    };
    use cloak_ui_kit::BreakUiHarness as H;

    pub(crate) fn synth_huge_message(i: usize) -> WorkspaceMessage {
        let (is_u, turn) = (i.is_multiple_of(2), i / 2 + 1);
        let content = if is_u {
            format!("Turn #{turn}: Verify `reconciliation_v12.rs` and SHA-256 preconditions.")
        } else {
            format!(
                "Reply #{turn}: Checked locally (`README.md:{}`).",
                (i % 40) + 1
            )
        };
        WorkspaceMessage {
            id: (i as u64) + 1,
            role: if is_u { "user" } else { "assistant" }.into(),
            content,
            mode: if i.is_multiple_of(4) {
                ChatMode::Agent
            } else {
                ChatMode::Ask
            },
            citations: if !is_u && i.is_multiple_of(5) {
                vec![format!("src/settlement_{turn}.rs:{}", (i % 80) + 1)]
            } else {
                Vec::new()
            },
            streaming: false,
            created_at: format!("{:02}:{:02}:{:02}", (i / 3600) % 24, (i / 60) % 60, i % 60),
            completion_status: None,
        }
    }

    fn build_huge_patch() -> StagedPatch {
        let edits = (0..8)
            .map(|i| {
                let rel = format!("packages/northwind/src/reconciliation_{i:02}.rs");
                let orig = format!("pub const V_{i}: &str = \"saturday_10am\";\n");
                let prop = format!("pub const V_{i}: &str = \"saturday_2pm\";\n");
                let unified_diff = build_unified_diff(&rel, &orig, &prop);
                StagedFileEdit {
                    summary: format!("{rel} · updated"),
                    base_sha256: format!("{i:064x}"),
                    proposed_sha256: format!("{:064x}", i + 100),
                    original_text: orig,
                    proposed_text: prop,
                    rel_path: rel,
                    unified_diff,
                    selected: true,
                    status: StagedFileStatus::Pending,
                }
            })
            .collect();
        StagedPatch {
            patch_id: "patch-breakui-huge".into(),
            grant_id: "grant-breakui".into(),
            grant_generation: 1,
            preference_revision: 1,
            headline: "8 files · Multi-file reconciliation update".into(),
            citations: vec!["packages/northwind/src/reconciliation_00.rs:1".into()],
            edits,
            candidate_digest: "deadbeef0123456789abcdef0123456789abcdef0123456789abcdef01234567"
                .into(),
            guest_check: GuestCheckState::Unavailable {
                host_os: std::env::consts::OS.into(),
                reason: "No signed Linux guest pack installed yet.".into(),
                setup_link: "cloak://local/offline".into(),
            },
            undo_records: Vec::new(),
            applied_operation_id: None,
            approval_binding: None,
        }
    }

    fn wrap(
        k: &str,
        b: ConversationThread,
        n: usize,
        huge: bool,
        p: Option<StagedPatch>,
    ) -> ChatRenderData {
        ChatRenderData {
            thread_key: k.into(),
            thread_summaries: vec![b.to_sidebar_summary(false)],
            active_thread: Some(Arc::new(b)),
            virtual_message_count: n,
            is_huge_virtual_10k: huge,
            huge_patch_override: p,
        }
    }

    pub(crate) fn build_worst_case_data(
        live: Option<&Arc<ConversationThread>>,
        mode: BreakUiMode,
    ) -> Option<ChatRenderData> {
        if mode == BreakUiMode::Empty {
            return Some(ChatRenderData {
                thread_key: "breakui:empty".into(),
                thread_summaries: Vec::new(),
                active_thread: None,
                virtual_message_count: 0,
                is_huge_virtual_10k: false,
                huge_patch_override: None,
            });
        }
        let mut b = live
            .filter(|_| mode != BreakUiMode::Normal)?
            .as_ref()
            .clone();
        match mode {
            BreakUiMode::One => {
                b.id = "thr-breakui-one".into();
                b.title = "Jo".into();
                b.messages = Arc::from(vec![synth_huge_message(0)]);
                b.staged_patch = None;
                b.run_state = AgentRunState::Ready;
                Some(wrap("breakui:one", b, 1, false, None))
            }
            BreakUiMode::WorstCase => {
                b.id = "thr-breakui-worst".into();
                b.title = format!(
                    "{} · {} · {} · {} · {} · {}",
                    H::WORST_SHORT_NAME,
                    H::WORST_ZWJ_EMOJI,
                    H::WORST_VIETNAMESE,
                    H::WORST_NAME,
                    H::WORST_EMAIL,
                    H::WORST_CJK_RTL
                );
                b.mode = ChatMode::Agent;
                b.run_state = AgentRunState::NeedsReview {
                    reason: "External edit detected during review. Nothing was saved.".into(),
                };
                let c0 = format!(
                    "{} · {} · {} · {}",
                    H::WORST_SUFFIX_NAME,
                    H::WORST_EMAIL,
                    H::WORST_MARKUP,
                    H::WORST_MULTILINE
                );
                b.messages = Arc::from(vec![
                    WorkspaceMessage {
                        content: c0,
                        ..synth_huge_message(0)
                    },
                    synth_huge_message(1),
                ]);
                use cloak_core::agent_home::JobState;
                use cloak_desktop_service::domains::workspace_agent::{
                    ChildActivity, WorkTraceStep, WorkTraceStepKind, WorkTraceVerdict,
                };
                b.work_traces.clear();
                let trace = b.work_traces.entry(2).or_default();
                trace.elapsed_ms = 485_321;
                for (i, (name, state, label)) in [
                    (H::WORST_EMAIL, JobState::Running, "Working"),
                    (H::WORST_CJK_RTL, JobState::Completed, "Ready"),
                    (H::WORST_SHORT_NAME, JobState::Failed, "No result"),
                    (
                        H::WORST_ZWJ_EMOJI,
                        JobState::AwaitingApproval,
                        "Pending approval",
                    ),
                    (
                        H::WORST_NAME,
                        JobState::StopUnconfirmed,
                        "Can’t recall message",
                    ),
                ]
                .into_iter()
                .enumerate()
                {
                    trace.steps.push(WorkTraceStep {
                        kind: WorkTraceStepKind::Child(ChildActivity {
                            id: uuid::Uuid::from_u128(1 + i as u128),
                            state,
                            ..Default::default()
                        }),
                        tool_name: name.to_string(),
                        summary: label.into(),
                        elapsed_ms: 121_100 * i as u64,
                        verdict: WorkTraceVerdict::Allowed,
                        redaction_count: 0,
                    });
                }
                let mut p = build_huge_patch();
                if let Some(f) = p.edits.first_mut() {
                    f.status = StagedFileStatus::ConflictStale;
                }
                b.staged_patch = Some(p.clone());
                b.preference_audit = TurnPreferenceAudit {
                    preference_revision: 42,
                    included_items: vec![format!("Concise diffs ({})", H::WORST_NAME)],
                    excluded_items: vec!["External-only (ExcludedByPolicy)".into()],
                    available_count: 14,
                    truncated: true,
                };
                b.tool_chronology = vec![ToolChronologyItem {
                    timestamp: "23:59:59".into(),
                    kind: "conflict".into(),
                    detail: "Refused apply due to external disk hash mismatch.".into(),
                }];
                Some(wrap("breakui:worst", b, 2, false, Some(p)))
            }
            BreakUiMode::Huge => {
                b.id = "thr-breakui-10k".into();
                b.title = "10,000-Message Virtualized Thread · Stress Test".into();
                b.mode = ChatMode::Agent;
                let p = build_huge_patch();
                b.staged_patch = Some(p.clone());
                b.run_state = AgentRunState::ReviewReady;
                Some(wrap("breakui:huge-10k", b, 10_000, true, Some(p)))
            }
            BreakUiMode::Normal | BreakUiMode::Empty => None,
        }
    }
}

#[cfg(any(debug_assertions, feature = "fixture-pilot"))]
pub(crate) use fixtures::{build_worst_case_data, synth_huge_message};
