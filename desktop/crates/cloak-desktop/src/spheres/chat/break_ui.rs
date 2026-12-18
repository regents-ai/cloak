//! Dev-only `/break-ui` worst-case data fixtures for Chat & Agent (`BreakUiMode`).
//!
//! Enters strictly at the data boundary (never hand-edits component markup):
//! - `WorstCase`: adversarial names, unbreakable filenames/hashes/emails, CJK/RTL/diacritics,
//!   missing optional fields, huge multi-file diff, stale conflict & unavailable guest state
//! - `Empty`: zero conversations, zero messages
//! - `One`: singular count pluralization checks (`1 file`, `1 message`, `1 preference`)
//! - `Huge`: 10,000-message virtualized thread (zero pagination footers!) + multi-file diff.

use cloak_desktop_service::{
    AgentRunState, ChatMode, ConversationThread, GuestCheckState, StagedFileEdit, StagedFileStatus,
    StagedPatch, ThreadSidebarSummary, ToolChronologyItem, TurnPreferenceAudit, WorkspaceMessage,
    build_unified_diff,
};
use cloak_ui_kit::{
    BreakUiMode, WORST_CJK_RTL, WORST_EMAIL, WORST_MARKUP, WORST_MULTILINE, WORST_NAME,
    WORST_SHORT_NAME, WORST_SUFFIX_NAME, WORST_VIETNAMESE, WORST_ZWJ_EMOJI,
};
use std::sync::Arc;

/// Projected view data rendered by the Chat & Agent workspace (either Live or BreakUI).
#[derive(Debug, Clone)]
pub(crate) struct ChatRenderData {
    pub thread_key: String,
    pub thread_summaries: Vec<ThreadSidebarSummary>,
    pub active_thread: Option<Arc<ConversationThread>>,
    /// O(1) virtualized message count (10,000 in `BreakUiMode::Huge` without cloning 10k rows!).
    pub virtual_message_count: usize,
    pub is_huge_virtual_10k: bool,
    pub huge_patch_override: Option<StagedPatch>,
}

/// Generates one virtualized row on demand for the 10,000-message `/break-ui` stress dataset.
pub(crate) fn synth_huge_message(index: usize) -> WorkspaceMessage {
    let is_user = index.is_multiple_of(2);
    let turn = index / 2 + 1;
    let content = if is_user {
        format!(
            concat!(
                "Turn #{}: Verify `src/modules/eu-west-compliance/",
                "quarterly_settlement_reconciliation_v12_final_signed.rs` ",
                "and hash `0x9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08`."
            ),
            turn
        )
    } else {
        format!(
            concat!(
                "Reply #{}: Checked locally on this device. Referenced `workshop.md:{}` ",
                "and preserved exact SHA-256 preconditions without writing disk."
            ),
            turn,
            (index % 40) + 1
        )
    };
    WorkspaceMessage {
        id: (index as u64) + 1,
        role: if is_user {
            "user".into()
        } else {
            "assistant".into()
        },
        content,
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

pub(crate) fn build_huge_multifile_patch() -> StagedPatch {
    let mut edits = Vec::new();
    for i in 0..8 {
        let rel = format!(
            "packages/northwind-holdings-v12/src/reconciliation_module_{i:02}_final_audited.rs"
        );
        let mut orig = String::new();
        let mut prop = String::new();
        for line in 1..=24 {
            orig.push_str(&format!(
                "pub const LINE_{i}_{line}: &str = \"old_value_{i}_{line}_saturday_10am\";\n"
            ));
            if line % 4 == 0 {
                prop.push_str(&format!(
                    "pub const LINE_{i}_{line}: &str = \"updated_value_{i}_{line}_saturday_2pm_verified\";\n"
                ));
            } else {
                prop.push_str(&format!(
                    "pub const LINE_{i}_{line}: &str = \"old_value_{i}_{line}_saturday_10am\";\n"
                ));
            }
        }
        let diff = build_unified_diff(&rel, &orig, &prop);
        edits.push(StagedFileEdit {
            rel_path: rel.clone(),
            summary: format!("{rel} · 6 lines updated"),
            base_sha256: format!("{i:064x}"),
            proposed_sha256: format!("{:064x}", i + 100),
            original_text: orig,
            proposed_text: prop,
            unified_diff: diff,
            selected: true,
            status: StagedFileStatus::Pending,
        });
    }
    StagedPatch {
        patch_id: "patch-breakui-huge".into(),
        grant_id: "grant-breakui".into(),
        grant_generation: 1,
        preference_revision: 1,
        headline: "8 files · Large multi-file reconciliation update (192 lines)".into(),
        citations: vec![
            "packages/northwind-holdings-v12/src/reconciliation_module_00_final_audited.rs:4"
                .into(),
            "docs/events/2026-12-16-schedule-confirmation-final-v9.md:12".into(),
        ],
        edits,
        candidate_digest: "deadbeef0123456789abcdef0123456789abcdef0123456789abcdef01234567".into(),
        guest_check: GuestCheckState::Unavailable {
            host_os: std::env::consts::OS.to_owned(),
            reason: concat!(
                "No signed execution-only Linux guest pack is installed yet. ",
                "No Linux check ran — original files remain untouched."
            )
            .into(),
            setup_link: "cloak://local/offline".into(),
        },
        undo_records: Vec::new(),
        applied_operation_id: None,
        approval_binding: None,
    }
}

pub(crate) fn build_worst_case_data(mode: BreakUiMode) -> Option<ChatRenderData> {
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
            let mut base = ConversationThread::preview("Jo", ChatMode::Ask);
            base.id = "thr-breakui-one".into();
            base.messages = Arc::from(vec![WorkspaceMessage {
                id: 1,
                role: "user".into(),
                content: "Check 1 file.".into(),
                mode: ChatMode::Ask,
                citations: vec!["index.md:1".into()],
                streaming: false,
                created_at: "09:00:01".into(),
                completion_status: None,
            }]);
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
            let title = format!(
                "{WORST_SHORT_NAME} · {WORST_ZWJ_EMOJI} · {WORST_VIETNAMESE} · {WORST_NAME} · {WORST_EMAIL} · {WORST_CJK_RTL}"
            );
            let mut base = ConversationThread::preview(&title, ChatMode::Agent);
            base.id = "thr-breakui-worst".into();
            base.pinned = true;
            base.selected_model_id = Some(
                "openrouter:anthropic/claude-sonnet-4.5-20261216-extended-context-enterprise-eu"
                    .into(),
            );
            base.selected_model =
                "openrouter:anthropic/claude-sonnet-4.5-20261216-extended-context-enterprise-eu"
                    .into();
            base.run_state = AgentRunState::NeedsReview {
                reason: concat!(
                    "Another editor changed packages/northwind-industries-holdings-",
                    "quarterly-reconciliation-report-2026-Q4-final-v12-signed.md ",
                    "during review. Nothing was saved."
                )
                .into(),
            };
            base.messages = Arc::from(vec![
                WorkspaceMessage {
                    id: 1,
                    role: "user".into(),
                    content: format!(
                        "{WORST_SUFFIX_NAME} — please check `{WORST_EMAIL}` and verify \
                         `sha256:9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08` \
                         across {WORST_CJK_RTL}, {WORST_MARKUP}, and {WORST_MULTILINE}."
                    ),
                    mode: ChatMode::Agent,
                    citations: Vec::new(),
                    streaming: false,
                    created_at: "23:59:59".into(),
                    completion_status: None,
                },
                WorkspaceMessage {
                    id: 2,
                    role: "assistant".into(),
                    content: concat!(
                        "**Finding:** `packages/northwind-industries-holdings-",
                        "quarterly-reconciliation-report-2026-Q4-final-v12-signed.md` ",
                        "changed externally while review was open. Zero bytes were written ",
                        "and no host shell command ran."
                    )
                    .into(),
                    mode: ChatMode::Agent,
                    citations: vec![
                        "packages/northwind-industries-holdings-quarterly-reconciliation-report-2026-Q4-final-v12-signed.md:142".into(),
                        "0x71C7656EC7ab88b098defB751B7401B5f6d8976F".into(),
                    ],
                    streaming: false,
                    created_at: "23:59:59".into(),
                    completion_status: None,
                },
            ]);
            let mut patch = build_huge_multifile_patch();
            if let Some(first) = patch.edits.first_mut() {
                first.status = StagedFileStatus::ConflictStale;
            }
            base.staged_patch = Some(patch.clone());
            base.preference_audit = TurnPreferenceAudit {
                preference_revision: 42,
                included_items: vec![
                    "Lead with the exact file change before prose (Aleksandra Wiśniewska-Kowalczyk)".into(),
                ],
                excluded_items: vec!["External-only module (ExcludedByPolicy)".into()],
                available_count: 14,
                truncated: true,
            };
            base.tool_chronology = vec![ToolChronologyItem {
                timestamp: "23:59:59".into(),
                kind: "conflict".into(),
                detail: "Refused apply before first write due to external disk hash mismatch."
                    .into(),
            }];
            let mut second = base.clone();
            second.id = "thr-breakui-worst-2".into();
            second.title = "Jo".into();
            second.saved = true;
            second.pinned = false;
            let summaries = vec![base.to_sidebar_summary(), second.to_sidebar_summary()];
            Some(ChatRenderData {
                thread_key: "breakui:worst".into(),
                thread_summaries: summaries,
                active_thread: Some(Arc::new(base)),
                virtual_message_count: 2,
                is_huge_virtual_10k: false,
                huge_patch_override: Some(patch),
            })
        }
        BreakUiMode::Huge => {
            let mut base = ConversationThread::preview(
                "10,000-Message Virtualized Thread · Stress Test",
                ChatMode::Agent,
            );
            base.id = "thr-breakui-10k".into();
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
