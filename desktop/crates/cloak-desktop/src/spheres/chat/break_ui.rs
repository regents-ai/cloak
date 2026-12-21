//! Chat & Agent view projection and dev-only `/break-ui` fixtures (feature-gated).

use cloak_desktop_service::{
    ConversationThread, StagedPatch, ThreadSidebarSummary, WorkspaceMessage,
};
use cloak_ui_kit::BreakUiMode;
const WORST_NAME: &str = cloak_ui_kit::BreakUiHarness::WORST_NAME;
const WORST_EMAIL: &str = cloak_ui_kit::BreakUiHarness::WORST_EMAIL;
const WORST_CJK_RTL: &str = cloak_ui_kit::BreakUiHarness::WORST_CJK_RTL;
const WORST_ZWJ_EMOJI: &str = cloak_ui_kit::BreakUiHarness::WORST_ZWJ_EMOJI;
const WORST_VIETNAMESE: &str = cloak_ui_kit::BreakUiHarness::WORST_VIETNAMESE;
const WORST_SHORT_NAME: &str = cloak_ui_kit::BreakUiHarness::WORST_SHORT_NAME;
const WORST_SUFFIX_NAME: &str = cloak_ui_kit::BreakUiHarness::WORST_SUFFIX_NAME;
const WORST_MARKUP: &str = cloak_ui_kit::BreakUiHarness::WORST_MARKUP;
const WORST_MULTILINE: &str = cloak_ui_kit::BreakUiHarness::WORST_MULTILINE;
use std::sync::Arc;

/// Projected view data rendered by the Chat & Agent workspace (either Live or BreakUI).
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
pub(crate) fn synth_huge_message(index: usize) -> WorkspaceMessage {
    WorkspaceMessage {
        id: (index as u64) + 1,
        role: if index.is_multiple_of(2) {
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

    pub(crate) fn synth_huge_message(index: usize) -> WorkspaceMessage {
        let is_user = index.is_multiple_of(2);
        let turn = index / 2 + 1;
        WorkspaceMessage {
            id: (index as u64) + 1,
            role: if is_user { "user" } else { "assistant" }.into(),
            content: if is_user {
                format!("Turn #{turn}: Verify `reconciliation_v12.rs` and SHA-256 preconditions.")
            } else {
                format!(
                    "Reply #{turn}: Checked locally (`workshop.md:{}`).",
                    (index % 40) + 1
                )
            },
            mode: if index.is_multiple_of(4) {
                ChatMode::Agent
            } else {
                ChatMode::Ask
            },
            citations: if !is_user && index.is_multiple_of(5) {
                vec![format!("src/settlement_{turn}.rs:{}", (index % 80) + 1)]
            } else {
                Vec::new()
            },
            streaming: false,
            created_at: format!(
                "{:02}:{:02}:{:02}",
                (index / 3600) % 24,
                (index / 60) % 60,
                index % 60
            ),
            completion_status: None,
        }
    }

    fn build_huge_multifile_patch() -> StagedPatch {
        let edits = (0..8)
            .map(|i| {
                let rel = format!("packages/northwind/src/reconciliation_{i:02}.rs");
                let orig = format!("pub const V_{i}: &str = \"saturday_10am\";\n");
                let prop = format!("pub const V_{i}: &str = \"saturday_2pm\";\n");
                let unified_diff = build_unified_diff(&rel, &orig, &prop);
                StagedFileEdit {
                    rel_path: rel.clone(),
                    summary: format!("{rel} · updated"),
                    base_sha256: format!("{i:064x}"),
                    proposed_sha256: format!("{:064x}", i + 100),
                    original_text: orig,
                    proposed_text: prop,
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
                host_os: std::env::consts::OS.to_owned(),
                reason: "No signed Linux guest pack installed yet.".into(),
                setup_link: "cloak://local/offline".into(),
            },
            undo_records: Vec::new(),
            applied_operation_id: None,
            approval_binding: None,
        }
    }

    pub(crate) fn build_worst_case_data(
        live_active: Option<&Arc<ConversationThread>>,
        mode: BreakUiMode,
    ) -> Option<ChatRenderData> {
        match mode {
            BreakUiMode::Normal => None,
            BreakUiMode::Empty => Some(ChatRenderData {
                thread_key: "breakui:empty".into(),
                thread_summaries: Vec::new(),
                active_thread: None,
                virtual_message_count: 0,
                is_huge_virtual_10k: false,
                huge_patch_override: None,
            }),
            BreakUiMode::One => {
                let mut base = live_active?.as_ref().clone();
                base.id = "thr-breakui-one".into();
                base.title = "Jo".into();
                base.messages = Arc::from(vec![synth_huge_message(0)]);
                base.staged_patch = None;
                base.run_state = AgentRunState::Ready;
                let summary = base.to_sidebar_summary();
                Some(ChatRenderData {
                    thread_key: "breakui:one".into(),
                    thread_summaries: vec![summary],
                    active_thread: Some(Arc::new(base)),
                    virtual_message_count: 1,
                    is_huge_virtual_10k: false,
                    huge_patch_override: None,
                })
            }
            BreakUiMode::WorstCase => {
                let mut base = live_active?.as_ref().clone();
                base.id = "thr-breakui-worst".into();
                base.title = format!(
                    "{WORST_SHORT_NAME} · {WORST_ZWJ_EMOJI} · {WORST_VIETNAMESE} · {WORST_NAME} · {WORST_EMAIL} · {WORST_CJK_RTL}"
                );
                base.mode = ChatMode::Agent;
                base.run_state = AgentRunState::NeedsReview {
                    reason: "External edit detected during review. Nothing was saved.".into(),
                };
                base.messages = Arc::from(vec![
                    WorkspaceMessage {
                        content: format!(
                            "{WORST_SUFFIX_NAME} · {WORST_EMAIL} · {WORST_MARKUP} · {WORST_MULTILINE}"
                        ),
                        ..synth_huge_message(0)
                    },
                    synth_huge_message(1),
                ]);
                let mut patch = build_huge_multifile_patch();
                if let Some(first) = patch.edits.first_mut() {
                    first.status = StagedFileStatus::ConflictStale;
                }
                base.staged_patch = Some(patch.clone());
                base.preference_audit = TurnPreferenceAudit {
                    preference_revision: 42,
                    included_items: vec![format!("Concise diffs ({WORST_NAME})")],
                    excluded_items: vec!["External-only (ExcludedByPolicy)".into()],
                    available_count: 14,
                    truncated: true,
                };
                base.tool_chronology = vec![ToolChronologyItem {
                    timestamp: "23:59:59".into(),
                    kind: "conflict".into(),
                    detail: "Refused apply due to external disk hash mismatch.".into(),
                }];
                let summary = base.to_sidebar_summary();
                Some(ChatRenderData {
                    thread_key: "breakui:worst".into(),
                    thread_summaries: vec![summary],
                    active_thread: Some(Arc::new(base)),
                    virtual_message_count: 2,
                    is_huge_virtual_10k: false,
                    huge_patch_override: Some(patch),
                })
            }
            BreakUiMode::Huge => {
                let mut base = live_active?.as_ref().clone();
                base.id = "thr-breakui-10k".into();
                base.title = "10,000-Message Virtualized Thread · Stress Test".into();
                base.mode = ChatMode::Agent;
                let patch = build_huge_multifile_patch();
                base.staged_patch = Some(patch.clone());
                base.run_state = AgentRunState::ReviewReady;
                let summary = base.to_sidebar_summary();
                Some(ChatRenderData {
                    thread_key: "breakui:huge-10k".into(),
                    thread_summaries: vec![summary],
                    active_thread: Some(Arc::new(base)),
                    virtual_message_count: 10_000,
                    is_huge_virtual_10k: true,
                    huge_patch_override: Some(patch),
                })
            }
        }
    }
}

#[cfg(any(debug_assertions, feature = "fixture-pilot"))]
pub(crate) use fixtures::{build_worst_case_data, synth_huge_message};
