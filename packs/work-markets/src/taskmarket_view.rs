//! Headless declarative view-model projection for `Work -> Taskmarket`.

use crate::catalog::TaskmarketPublicBrief;
use crate::taskmarket::{
    TaskmarketQueueItem, TaskmarketSubmissionRow, brief_expects_video, chain_display_name,
    file_revision, op_phase_label,
};
use crate::view_dsl::checkbox;
use cloak_core::agents::DetectedCodingTool;
use cloak_core::taskmarket::{
    CombinedLegalDocument, MarketEvent, OpKind, OpPhase, QuarantinedSubmissionReport,
    TASKMARKET_NETWORKS, TASKMARKET_TEMPO_CHAIN_ID, TapStatusSummary, TaskmarketSnapshot,
    WalletBalanceSummary, WorkspaceDeliverableCandidate, is_tap_supported_chain, task_link_target,
};
use cloak_core::vault::WalletKind;
use cloak_pack_sdk::path_safety::{
    end_truncate, format_bytes, format_usd_micros, middle_truncate, pick, plural,
};
use cloak_pack_sdk::view_model::{ViewAction, ViewBlock, ViewPage, ViewRows, ViewTone};
use std::path::Path;
use uuid::Uuid;

pub const SLOT_IMPORT_KEY: u8 = 0;
pub const SLOT_WITHDRAW_BAR: u8 = 1;
pub const SLOT_WORKER_BAR: u8 = 2;
pub const SLOT_POST_FORM: u8 = 3;

#[derive(Debug, Clone)]
pub enum TmCmd {
    RetryLookup,
    OpenSettings,
    UseDirectLookup,
    DismissLookup,
    RetryDetail,
    RefreshSnap,
    ToggleSetup,
    CreateWallet,
    ReuseWallet(WalletKind),
    ToggleImportKey,
    SelectChain(u64),
    ToggleEnable(bool),
    TogglePause(bool),
    LoadLegal,
    AcceptLegal,
    ToggleLegalConfirm,
    TapStatus,
    TapEnrol,
    TapPoll(Option<String>),
    TapRemoveKey,
    TestMicroVm,
    OpenRuntimePacks,
    OpenVisaTab,
    OpenExternal(&'static str, String),
    RefreshBalance,
    OpenPrivateFunds,
    LaunchIsolatedDraft,
    RefreshTools,
    AssignAgent(Option<String>),
    CopyText(String),
    ConnectAgent,
    ScanWorkspace(String),
    PickFile(String),
    PrepareSubmit(String),
    UnselectArtifact(String),
    StageFile(String, String),
    PrepareSettle(String),
    PrepareRefund(String),
    InspectSub(String, String),
    AcceptSub(String, String, Option<String>),
    RejectSub(String, String),
    ApproveOp(Uuid, Option<String>, String),
    CancelOp(Uuid),
    ReconcileOp(Uuid),
    TogglePostTask,
    LoadActionQueue,
    PollEvents,
    LookupTask(String),
    LoadHighlighted,
    OpenHighlighted(usize, bool),
    ReconcileAll,
}

pub struct TmSelectedRef<'a> {
    pub id: &'a str,
    pub flagged_untrusted: bool,
    pub public_brief: Option<&'a TaskmarketPublicBrief>,
}

pub struct TmHandoffRef<'a> {
    pub tool_id: Option<&'a str>,
    pub tool_name: &'a str,
    pub workspace_path: &'a Path,
    pub shell_command: Option<&'a str>,
    pub prompt_seed: &'a str,
    pub preview: String,
    pub wired: bool,
    pub requires_tap: bool,
    pub tap_ready: bool,
}

pub struct TmHighlightedRef<'a> {
    pub title: &'a str,
    pub subtitle: &'a str,
    pub value: Option<String>,
    pub flagged_untrusted: bool,
}

pub struct TaskmarketViewInput<'a> {
    pub locked: bool,
    pub preview: bool,
    pub net_allowed: bool,
    pub blocked: bool,
    pub op_busy: bool,
    pub refresh_busy: bool,
    pub aux_busy: bool,
    pub tools_loaded: bool,
    pub tap_ready: bool,
    pub tap_pending: bool,
    pub pending_lookup_query: Option<&'a str>,
    pub lookup_hint: (&'static str, bool),
    pub highlighted_partial_error: Option<&'a str>,
    pub detail_retry: Option<(&'a str, &'a str)>,
    pub snapshot: Option<&'a TaskmarketSnapshot>,
    pub cloak_wallets: &'a [(WalletKind, String)],
    pub active_chain_id: u64,
    pub wallet_configured: bool,
    pub is_enabled: bool,
    pub has_legal_receipt: bool,
    pub needs_onboarding: bool,
    pub show_setup: bool,
    pub has_import_key_input: bool,
    pub has_withdraw_inputs: bool,
    pub legal_doc: Option<&'a CombinedLegalDocument>,
    pub show_legal_text: bool,
    pub legal_confirmed: bool,
    pub tap_status: Option<&'a TapStatusSummary>,
    pub balance: Option<&'a WalletBalanceSummary>,
    pub selected: Option<TmSelectedRef<'a>>,
    pub assignment_hint: (bool, &'static str),
    pub detected_tools: &'a [DetectedCodingTool],
    pub handoff: Option<TmHandoffRef<'a>>,
    pub selected_artifact_ids: &'a [String],
    pub workspace_files: &'a [WorkspaceDeliverableCandidate],
    pub show_submissions: bool,
    pub submissions: &'a [TaskmarketSubmissionRow],
    pub quarantined_report: Option<&'a QuarantinedSubmissionReport>,
    pub focused_op_id: Option<Uuid>,
    pub show_post_task: bool,
    pub has_post_inputs: bool,
    pub show_queue_events: bool,
    pub action_queue: &'a [TaskmarketQueueItem],
    pub recent_events: &'a [MarketEvent],
    pub highlighted_summary: &'a str,
    pub highlighted: &'a [TmHighlightedRef<'a>],
    pub microvm_ready: bool,
    pub microvm_needs_pack: bool,
    pub microvm_verified: bool,
    pub microvm_busy: bool,
    pub microvm_detail: &'a str,
}

pub fn build_taskmarket_blocks(i: &TaskmarketViewInput<'_>) -> Vec<ViewBlock<TmCmd>> {
    use TmCmd::*;
    let mut page = ViewPage::default();
    if let Some(q) = i.pending_lookup_query {
        let (reason, offer_direct) = i.lookup_hint;
        let mut acts = vec![ViewAction::ghost("tm-retry", "Retry", false, RetryLookup)];
        if !i.locked && !i.net_allowed {
            acts.push(ViewAction::ghost(
                "tm-settings",
                "Open Settings",
                false,
                OpenSettings,
            ));
        } else if offer_direct {
            acts.push(ViewAction::ghost(
                "tm-direct",
                "Use Direct",
                false,
                UseDirectLookup,
            ));
        }
        acts.push(ViewAction::ghost(
            "tm-dismiss",
            "Dismiss",
            false,
            DismissLookup,
        ));
        page.banner(
            None,
            ViewTone::SecurityOrange,
            format!("Task lookup queued · {}", middle_truncate(q, 42)),
            Some(reason.into()),
            acts,
        );
    }
    if let Some(e) = i.highlighted_partial_error {
        page.banner(None, ViewTone::SecurityOrange, e, None, vec![]);
    }
    if let Some((row_id, err)) = i.detail_retry {
        page.banner(
            Some("tm-detail-retry-banner"),
            ViewTone::SecurityOrange,
            format!("Full brief unavailable for {row_id}"),
            Some(err.into()),
            vec![ViewAction::primary(
                "tm-detail-retry-btn",
                "Retry",
                false,
                RetryDetail,
            )],
        );
    }

    page.rows("taskmarket-workflow-group", |r| {
        if !i.preview {
            push_setup_rows(r, i);
        }
        push_selected_task_rows(r, i);
        if !i.preview {
            push_operations_rows(r, i);
            push_requester_and_feeds_rows(r, i);
        }
        push_microvm_row(r, i);
        r.act(
            "Highlighted tasks",
            i.highlighted_summary,
            ViewAction::ghost(
                "tm-load-highlighted-btn",
                pick(i.refresh_busy, "Loading…", "Load Highlighted"),
                i.blocked || i.refresh_busy,
                LoadHighlighted,
            ),
        );
        for (ix, hl) in i.highlighted.iter().enumerate() {
            let mut acts = vec![ViewAction::ghost(
                format!("tm-hl-select-{ix}"),
                "Inspect",
                false,
                OpenHighlighted(ix, false),
            )];
            if !hl.flagged_untrusted && !i.locked {
                acts.push(ViewAction::ghost(
                    format!("tm-hl-chat-{ix}"),
                    "Isolated Chat",
                    false,
                    OpenHighlighted(ix, true),
                ));
            }
            let value = hl.value.as_deref().unwrap_or("Open");
            r.acts(
                end_truncate(hl.title, 48),
                format!("{value} · {}", end_truncate(hl.subtitle, 56)),
                acts,
            );
        }
        r.act(
            "Reconcile",
            "Reconcile dispatched or uncertain operations via GET /api/intents.",
            ViewAction::ghost(
                "tm-reconcile-ops",
                "Inspect Reconcile",
                i.blocked || i.op_busy,
                ReconcileAll,
            ),
        );
    });
    page.into_blocks()
}

fn push_setup_rows(r: &mut ViewRows<TmCmd>, i: &TaskmarketViewInput<'_>) {
    use TmCmd::*;
    let addr_label = i
        .snapshot
        .and_then(|sn| sn.wallet_status.wallet_address.as_deref())
        .map(|a| middle_truncate(a, 16))
        .unwrap_or_else(|| "No wallet".into());
    let paused = i.snapshot.is_some_and(|sn| sn.config.paused);
    let state_label = if !i.wallet_configured {
        "Wallet setup needed"
    } else if !i.is_enabled {
        "Disabled"
    } else if paused {
        "Paused"
    } else {
        "Ready"
    };
    let tap_lbl = if i.tap_ready {
        "TAP verified"
    } else if i.tap_pending {
        "TAP pending"
    } else {
        "TAP not set up"
    };
    r.acts(
        "Taskmarket wallet & setup",
        format!(
            "{state_label} · {} · {addr_label} · {} · {tap_lbl}",
            chain_display_name(i.active_chain_id),
            pick(i.has_legal_receipt, "Legal accepted", "Legal pending"),
        ),
        vec![
            ViewAction::ghost("tm-refresh-snap", "Refresh", false, RefreshSnap),
            ViewAction::active(
                "tm-toggle-setup",
                pick(i.show_setup, "Hide Setup", "Setup & Wallet"),
                i.needs_onboarding,
                false,
                ToggleSetup,
            ),
        ],
    );
    if !i.show_setup {
        return;
    }
    let dis = i.locked || i.op_busy;
    let mut wallet_acts = vec![ViewAction::primary(
        "tm-create-wallet",
        pick(
            i.wallet_configured,
            "Dedicated Wallet Ready",
            "Create Dedicated Wallet",
        ),
        dis || i.wallet_configured,
        CreateWallet,
    )];
    for (kind, addr) in i.cloak_wallets {
        wallet_acts.push(ViewAction::ghost(
            format!("tm-reuse-wallet-{}", kind.title().to_ascii_lowercase()),
            format!("Reuse {} ({})", kind.title(), middle_truncate(addr, 12)),
            dis,
            ReuseWallet(*kind),
        ));
    }
    wallet_acts.push(ViewAction::ghost(
        "tm-toggle-import-key",
        pick(i.has_import_key_input, "Hide Import", "Import Key…"),
        dis,
        ToggleImportKey,
    ));
    r.acts("Wallet", "", wallet_acts);
    if i.has_import_key_input {
        r.slot(SLOT_IMPORT_KEY);
    }

    let mut net_acts: Vec<_> = TASKMARKET_NETWORKS
        .iter()
        .map(|net| {
            ViewAction::active(
                format!("tm-chain-{}", net.chain_id),
                format!("{} ({})", net.display_name, net.token_symbol),
                net.chain_id == i.active_chain_id,
                dis,
                SelectChain(net.chain_id),
            )
        })
        .collect();
    net_acts.push(ViewAction::active(
        "tm-toggle-enable",
        pick(i.is_enabled, "Disable Taskmarket", "Enable Taskmarket"),
        !i.is_enabled,
        dis,
        ToggleEnable(!i.is_enabled),
    ));
    net_acts.push(ViewAction::ghost(
        "tm-toggle-pause",
        pick(paused, "Resume Earning", "Pause Earning"),
        dis,
        TogglePause(!paused),
    ));
    r.acts("Network & Status", "", net_acts);

    let legal_detail = i
        .legal_doc
        .map(|d| {
            format!(
                "Bundle {} · {} sections",
                d.bundle_version,
                d.sections.len()
            )
        })
        .unwrap_or_else(|| "Review & sign Taskmarket terms before paid or verified writes.".into());
    r.acts(
        "Legal terms",
        legal_detail,
        vec![
            ViewAction::ghost(
                "tm-load-legal",
                "Review Legal Terms",
                i.blocked || i.op_busy,
                LoadLegal,
            ),
            ViewAction::primary(
                "tm-accept-legal",
                "Sign & Accept Legal",
                i.blocked || i.op_busy || !i.wallet_configured || !i.legal_confirmed,
                AcceptLegal,
            ),
        ],
    );
    if i.show_legal_text
        && let Some(doc) = i.legal_doc
    {
        r.ctrls(
            "Combined Taskmarket terms",
            end_truncate(&doc.combined_markdown, 650),
            vec![checkbox(
                "tm-legal-confirm-checkbox",
                "I reviewed the combined Taskmarket terms and want to sign acceptance with my wallet.",
                i.legal_confirmed,
                i.locked,
                ToggleLegalConfirm,
            )],
        );
    }

    let tap_chain_ok = is_tap_supported_chain(i.active_chain_id);
    let tap_verified = i.tap_status.is_some_and(|t| t.ready_to_sign) || i.tap_ready;
    let has_local_tap = i.tap_status.is_some_and(|t| t.has_local_key);
    let sid = i
        .tap_status
        .filter(|t| !t.ready_to_sign)
        .and_then(|t| t.pending_session.as_ref())
        .map(|p| p.session_id.clone());
    let tap_verify_url = i
        .tap_status
        .filter(|t| !t.ready_to_sign)
        .and_then(|t| t.pending_session.as_ref())
        .map(|p| p.verification_url.clone())
        .filter(|u| u.starts_with("https://"));
    let mut tap_acts = Vec::new();
    if !tap_chain_ok {
        tap_acts.push(ViewAction::primary(
            "tm-tap-switch-tempo",
            "Switch to Tempo",
            dis,
            SelectChain(TASKMARKET_TEMPO_CHAIN_ID),
        ));
    } else if tap_verified {
        tap_acts.push(ViewAction::ghost(
            "tm-tap-status",
            "Check Status",
            i.blocked || i.op_busy,
            TapStatus,
        ));
        if has_local_tap {
            tap_acts.push(ViewAction::danger(
                "tm-tap-remove-key",
                "Remove Local Key",
                dis,
                TapRemoveKey,
            ));
        }
    } else {
        tap_acts.push(ViewAction::ghost(
            "tm-tap-status",
            "Check TAP",
            i.blocked || i.op_busy,
            TapStatus,
        ));
        tap_acts.push(ViewAction::primary(
            "tm-tap-enrol",
            "Start TAP Enrolment",
            i.blocked || i.op_busy || !i.wallet_configured,
            TapEnrol,
        ));
        if sid.is_some() {
            tap_acts.push(ViewAction::ghost(
                "tm-tap-poll",
                "Poll TAP",
                i.blocked || i.op_busy,
                TapPoll(sid),
            ));
        }
        if let Some(url) = tap_verify_url
            && !i.blocked
        {
            tap_acts.push(ViewAction::primary(
                "tm-tap-open-url",
                "Open TAP Verification ↗",
                false,
                OpenExternal("tm-tap-ext", url),
            ));
        }
        if has_local_tap {
            tap_acts.push(ViewAction::danger(
                "tm-tap-remove-key",
                "Remove Local Key",
                dis,
                TapRemoveKey,
            ));
        }
    }
    tap_acts.push(ViewAction::ghost(
        "tm-open-visa-tab",
        "Open Visa CLI Tab",
        false,
        OpenVisaTab,
    ));
    let tap_sub = if !tap_chain_ok {
        "Visa TAP runs on Tempo networks (Tempo Mainnet 4217 / Moderato 42431).".into()
    } else if tap_verified {
        let key_part = i
            .tap_status
            .and_then(|t| t.key_id.as_deref())
            .map(|k| format!(" · Key {}", middle_truncate(k, 18)))
            .unwrap_or_default();
        format!(
            "Verified on {}{key_part} · RFC 9421 signing attaches to TAP bounties & Create Requests.",
            chain_display_name(i.active_chain_id)
        )
    } else {
        i.tap_status
            .and_then(|t| {
                t.pending_session
                    .as_ref()
                    .filter(|p| !p.verification_url.is_empty())
                    .map(|p| {
                        format!(
                            "Card check {} — finish in browser ($0 check), then click Poll TAP.",
                            p.status
                        )
                    })
                    .or_else(|| t.wallet_verification_state.clone())
            })
            .unwrap_or_else(|| {
                "Verify once on Tempo ($0 card check) for TAP-gated bounties & Create Requests."
                    .into()
            })
    };
    r.acts("Visa TAP identity", end_truncate(&tap_sub, 120), tap_acts);

    let bal_sub = i
        .balance
        .map(|b| {
            if b.rpc_error.is_some() {
                return "Balance unavailable · Check again".to_owned();
            }
            if cloak_core::taskmarket::network_spec_for_chain(b.chain_id)
                .is_some_and(|n| n.gas_sponsored)
            {
                return format!(
                    "{} {} · Gas sponsored",
                    format_usd_micros(b.stable_micro_usd),
                    b.stable_symbol
                );
            }
            format!(
                "{} {} · {} wei {}",
                format_usd_micros(b.stable_micro_usd),
                b.stable_symbol,
                b.native_wei,
                b.native_symbol
            )
        })
        .unwrap_or_else(|| {
            "Step 1 of 2: Public transfer → Step 2 of 2: Shield into pool (required for privacy)."
                .into()
        });
    r.acts(
        "Earnings & Private Funds",
        bal_sub,
        vec![
            ViewAction::ghost(
                "tm-refresh-balance",
                "Check Balance",
                i.blocked || i.op_busy || !i.wallet_configured,
                RefreshBalance,
            ),
            ViewAction::ghost(
                "tm-deposit-private",
                "Deposit into Private Funds",
                false,
                OpenPrivateFunds,
            ),
        ],
    );
    if i.has_withdraw_inputs {
        r.steps(
            "tm-withdraw-steps",
            [
                ("1. Public Withdraw", 1u8),
                ("2. Shield in Private Funds", 0),
            ],
        );
        r.slot(SLOT_WITHDRAW_BAR);
    }
}

fn push_microvm_row(r: &mut ViewRows<TmCmd>, i: &TaskmarketViewInput<'_>) {
    use TmCmd::*;
    if i.preview {
        return;
    }
    let mut acts = Vec::new();
    if i.microvm_ready {
        acts.push(ViewAction::ghost(
            "tm-test-microvm",
            pick(
                i.microvm_busy,
                "Testing MicroVM…",
                pick(
                    i.microvm_verified,
                    "Re-test MicroVM",
                    "Test / Start MicroVM",
                ),
            ),
            i.locked || i.microvm_busy,
            TestMicroVm,
        ));
    } else if i.microvm_needs_pack {
        acts.push(ViewAction::primary(
            "tm-install-linux-vm-pack",
            "Install Linux VM Pack…",
            i.locked,
            OpenRuntimePacks,
        ));
    } else {
        acts.push(ViewAction::ghost(
            "tm-open-runtime-packs",
            "Runtime Packs…",
            i.locked,
            OpenRuntimePacks,
        ));
    }
    r.acts("Isolated Linux MicroVM", i.microvm_detail, acts);
}

fn push_selected_task_rows(r: &mut ViewRows<TmCmd>, i: &TaskmarketViewInput<'_>) {
    use TmCmd::*;
    let sel_brief = i.selected.as_ref().and_then(|s| s.public_brief);
    let wrong_chain_target = sel_brief
        .filter(|b| b.is_wrong_chain(i.active_chain_id))
        .and_then(|b| b.chain_id);
    let task_expired = sel_brief.is_some_and(TaskmarketPublicBrief::is_expired);
    let task_closed = sel_brief.is_some_and(TaskmarketPublicBrief::is_closed_or_inactive);
    if let Some(target_cid) = wrong_chain_target {
        let target_name = chain_display_name(target_cid);
        let active_name = chain_display_name(i.active_chain_id);
        let extra = if task_expired {
            " This task has also expired and is read-only."
        } else if task_closed {
            " This task is no longer accepting entries."
        } else {
            ""
        };
        r.banner(
            Some("tm-wrong-chain-banner"),
            ViewTone::SecurityOrange,
            format!("Task is on {target_name} (active network: {active_name})"),
            Some(format!(
                "Switch to {target_name} to interact with this task.{extra}"
            )),
            vec![ViewAction::primary(
                "tm-switch-task-chain",
                format!("Switch to {target_name}"),
                i.locked || i.op_busy,
                SelectChain(target_cid),
            )],
        );
    } else if task_expired || task_closed {
        let title = if task_expired {
            "Task has expired (read-only)"
        } else {
            "Submission window is closed (read-only)"
        };
        r.banner(
            Some("tm-inactive-task-banner"),
            ViewTone::SecurityOrange,
            title,
            Some("Entries, bids, pitches, and new submissions are disabled for this task.".into()),
            vec![],
        );
    }
    if let Some(b) = sel_brief {
        let links = b
            .web_url
            .clone()
            .filter(|u| task_link_target(u).is_some())
            .map(|url| {
                ViewAction::ghost(
                    "tm-web",
                    "Open on Taskmarket ↗",
                    false,
                    OpenExternal("tm-ext", url),
                )
            })
            .into_iter()
            .collect();
        r.acts(
            "Selected task",
            b.summary_line(i.tap_ready, i.tap_pending),
            links,
        );
        if b.is_full_detail && !b.description.is_empty() {
            r.kv(
                "Untrusted task brief",
                end_truncate(&b.description, 420),
                "",
            );
            if brief_expects_video(&b.description) {
                r.kv(
                    "Video deliverable",
                    "Save your .mp4 in the workspace folder (MP4 upload up to 500 MB; verify audio & duration before submitting).",
                    "",
                );
            }
        }
    }
    let (disabled, hint) = i.assignment_hint;
    r.act(
        "Assign to personal agent",
        hint,
        ViewAction::primary(
            "tm-launch-isolated-draft",
            "Open Isolated Local Chat",
            disabled,
            LaunchIsolatedDraft,
        ),
    );
    let Some(sel) = &i.selected else {
        return;
    };
    r.act(
        "Detected local agents",
        plural(i.detected_tools.len(), "agent", "agents"),
        ViewAction::ghost(
            "tm-scan",
            pick(i.tools_loaded, "Refresh Agents", "Scan Agents"),
            i.aux_busy || i.locked,
            RefreshTools,
        ),
    );
    let mut agents: Vec<_> = i
        .detected_tools
        .iter()
        .map(|tool| {
            let status = pick(tool.wired, "Wired", "Connect MCP");
            ViewAction::ghost(
                format!("tm-assign-{}", tool.id),
                format!("{} · {status}", tool.name),
                i.aux_busy || disabled,
                AssignAgent(Some(tool.id.clone())),
            )
        })
        .collect();
    agents.push(ViewAction::ghost(
        "tm-assign-other",
        "Prepare Workspace & Copy Brief",
        i.aux_busy || disabled,
        AssignAgent(None),
    ));
    r.acts("Assign workspace", "", agents);

    if let Some(h) = &i.handoff {
        let path = h.workspace_path.to_string_lossy();
        let mut acts = Vec::new();
        if let Some(cmd) = h.shell_command {
            acts.push(ViewAction::ghost(
                "Copy Command",
                "Copy Command",
                false,
                CopyText(cmd.to_owned()),
            ));
        }
        acts.push(ViewAction::ghost(
            "Copy Prompt",
            "Copy Prompt",
            false,
            CopyText(h.prompt_seed.to_owned()),
        ));
        acts.push(ViewAction::ghost(
            "Copy Path",
            "Copy Path",
            false,
            CopyText(path.to_string()),
        ));
        if !h.wired && h.tool_id.is_some() {
            acts.push(ViewAction::ghost(
                "tm-connect",
                "Connect in Apps",
                false,
                ConnectAgent,
            ));
        }
        r.acts(
            format!("{} · {}", h.tool_name, middle_truncate(&path, 64)),
            h.preview.clone(),
            acts,
        )
        .kv(
            "Manual execution",
            "Cloak prepared the isolated workspace and never runs agents automatically.",
            "",
        );
        if h.requires_tap && !h.tap_ready {
            r.banner(
                None,
                ViewTone::SecurityOrange,
                "Visa TAP verification is not active yet — complete TAP setup on Tempo before submitting.",
                None,
                vec![],
            );
        }
    }

    let (tid, dis) = (sel.id, i.locked || i.op_busy);
    let write_blocked =
        dis || sel.flagged_untrusted || wrong_chain_target.is_some() || task_expired || task_closed;
    let stage_sub = if wrong_chain_target.is_some() {
        "Switch to the task's network above before preparing submissions or worker actions."
    } else if task_expired || task_closed {
        "Task is read-only; staging and new submissions are disabled."
    } else if i.selected_artifact_ids.is_empty() {
        "Scan workspace or pick a deliverable (.mp4 up to 500 MB, .json, .md, .zip) to stage & check."
    } else {
        "Staging the same file again replaces its selected revision."
    };
    r.acts(
        "Deliverables & submission",
        stage_sub,
        vec![
            ViewAction::ghost(
                "tm-scan-workspace",
                "Scan Workspace",
                dis,
                ScanWorkspace(tid.into()),
            ),
            ViewAction::ghost(
                "tm-pick-file",
                "Pick & Stage File…",
                dis || task_expired || task_closed,
                PickFile(tid.into()),
            ),
            ViewAction::primary(
                "tm-prepare-submit",
                format!("Prepare Submit ({})", i.selected_artifact_ids.len()),
                write_blocked || i.selected_artifact_ids.is_empty(),
                PrepareSubmit(tid.into()),
            ),
        ],
    );
    for id in i.selected_artifact_ids {
        let Some(art) = i
            .snapshot
            .and_then(|snap| snap.artifacts.iter().find(|a| a.artifact_id == *id))
        else {
            continue;
        };
        r.act(
            art.file_name.clone(),
            file_revision(art),
            ViewAction::ghost(
                format!("tm-remove-{id}"),
                "Remove",
                dis,
                UnselectArtifact(id.clone()),
            ),
        );
    }
    for (ix, file) in i.workspace_files.iter().take(6).enumerate() {
        r.act(
            middle_truncate(&file.relative_path, 48),
            format!("{} · {}", file.mime_type, format_bytes(file.size_bytes)),
            ViewAction::ghost(
                format!("tm-stage-ws-{ix}"),
                pick(file.already_staged, "Re-Stage", "Stage & Check"),
                dis,
                StageFile(tid.into(), file.full_path.clone()),
            ),
        );
    }
    r.slot(SLOT_WORKER_BAR);

    if i.show_submissions {
        r.acts(
            format!("Task submissions ({})", i.submissions.len()),
            "Inspect submissions in quarantine before accepting (pays worker for this task).",
            vec![
                ViewAction::ghost(
                    "tm-prepare-settle",
                    "Prepare Settle",
                    dis,
                    PrepareSettle(tid.into()),
                ),
                ViewAction::ghost(
                    "tm-prepare-refund",
                    "Prepare Refund",
                    dis,
                    PrepareRefund(tid.into()),
                ),
            ],
        );
        for (ix, sub_row) in i.submissions.iter().take(8).enumerate() {
            let w_lbl = sub_row
                .worker_address
                .as_deref()
                .map(|a| middle_truncate(a, 16))
                .unwrap_or_else(|| "unknown worker".into());
            let title = sub_row
                .reference_code
                .as_deref()
                .unwrap_or(&sub_row.submission_id);
            r.acts(
                format!("{} · {}", middle_truncate(title, 20), sub_row.status),
                format!("Worker {w_lbl}"),
                vec![
                    ViewAction::ghost(
                        format!("tm-sub-inspect-{ix}"),
                        "Inspect",
                        i.blocked || i.op_busy,
                        InspectSub(tid.into(), sub_row.submission_id.clone()),
                    ),
                    ViewAction::primary(
                        format!("tm-sub-accept-{ix}"),
                        "Accept (Pay Worker)",
                        dis,
                        AcceptSub(
                            tid.into(),
                            sub_row.submission_id.clone(),
                            sub_row.worker_address.clone(),
                        ),
                    ),
                    ViewAction::danger(
                        format!("tm-sub-reject-{ix}"),
                        "Reject",
                        dis,
                        RejectSub(tid.into(), sub_row.submission_id.clone()),
                    ),
                ],
            );
        }
        if let Some(rep) = i.quarantined_report {
            let clean =
                rep.all_hashes_matched && rep.all_checks_passed && rep.safety_reasons.is_empty();
            r.banner(
                None,
                pick(clean, ViewTone::InfoBlue, ViewTone::SecurityOrange),
                format!(
                    "Quarantined {} · {} file(s) · hashes {} · checks {} · {}",
                    middle_truncate(&rep.submission_id, 16),
                    rep.files.len(),
                    pick(rep.all_hashes_matched, "OK", "MISMATCH"),
                    pick(rep.all_checks_passed, "OK", "FAILED"),
                    rep.safety_risk_level
                ),
                None,
                vec![],
            );
        }
    }
}

fn push_operations_rows(r: &mut ViewRows<TmCmd>, i: &TaskmarketViewInput<'_>) {
    use TmCmd::*;
    let Some(snap) = i.snapshot.filter(|s| !s.operations.is_empty()) else {
        return;
    };
    let mut ops: Vec<_> = snap.operations.iter().rev().take(8).collect();
    if let Some(focused) = i.focused_op_id {
        if let Some(pos) = ops.iter().position(|o| o.op_id == focused) {
            let item = ops.remove(pos);
            ops.insert(0, item);
        } else if let Some(item) = snap.operations.iter().find(|o| o.op_id == focused) {
            ops.insert(0, item);
            ops.truncate(8);
        }
    }
    for (ix, op) in ops.into_iter().enumerate() {
        let summary = if op.approval_summary.trim().is_empty() {
            cloak_pack_sdk::path_safety::humanize_debug_enum(&format!("{:?}", op.kind))
        } else {
            op.approval_summary.clone()
        };
        let mut acts = Vec::new();
        match op.phase {
            OpPhase::Prepared | OpPhase::Approved => {
                let mut missing_file = false;
                if op.kind == OpKind::SubmitWork {
                    for id in op.effective_artifact_ids() {
                        if let Some(art) = snap.artifacts.iter().find(|a| a.artifact_id == id) {
                            r.kv(format!("Submit {}", art.file_name), file_revision(art), "");
                        } else {
                            missing_file = true;
                            r.kv(
                                "Missing deliverable",
                                "A file is unavailable. Cancel and prepare the submission again.",
                                "",
                            );
                        }
                    }
                }
                acts.push(ViewAction::primary(
                    format!("tm-op-approve-{ix}"),
                    pick(
                        op.phase == OpPhase::Approved,
                        "Execute Now",
                        "Approve & Execute",
                    ),
                    i.blocked || i.op_busy || missing_file,
                    ApproveOp(op.op_id, op.artifact_id.clone(), summary.clone()),
                ));
                acts.push(ViewAction::danger(
                    format!("tm-op-cancel-{ix}"),
                    "Cancel",
                    i.locked || i.op_busy,
                    CancelOp(op.op_id),
                ));
            }
            OpPhase::Reconciling
            | OpPhase::Dispatched
            | OpPhase::PaymentSigned
            | OpPhase::ChallengeRequested => {
                acts.push(ViewAction::primary(
                    format!("tm-op-reconcile-{ix}"),
                    "Reconcile",
                    i.blocked || i.op_busy,
                    ReconcileOp(op.op_id),
                ));
            }
            _ => {}
        }
        let by = op
            .proposed_by
            .as_deref()
            .map(|p| format!(" · by {p}"))
            .unwrap_or_default();
        let cost = if op.approved_max_micro_usd > 0 {
            format!(" · max {}", format_usd_micros(op.approved_max_micro_usd))
        } else {
            String::new()
        };
        r.acts(
            end_truncate(&summary, 52),
            format!(
                "{} · {}{by}{cost}",
                op_phase_label(op.phase),
                end_truncate(&op.exact_effect, 72)
            ),
            acts,
        );
        let op_steps = match op.phase {
            OpPhase::Prepared => [
                ("Prepared", 1u8),
                ("Approved", 0),
                ("Submitted", 0),
                ("Confirmed", 0),
            ],
            OpPhase::Approved => [
                ("Prepared", 2),
                ("Approved", 1),
                ("Submitted", 0),
                ("Confirmed", 0),
            ],
            OpPhase::ChallengeRequested
            | OpPhase::PaymentSigned
            | OpPhase::Dispatched
            | OpPhase::Reconciling => [
                ("Prepared", 2),
                ("Approved", 2),
                ("Submitted", 1),
                ("Confirmed", 0),
            ],
            OpPhase::Completed => [
                ("Prepared", 2),
                ("Approved", 2),
                ("Submitted", 2),
                ("Confirmed", 2),
            ],
            OpPhase::Failed | OpPhase::Cancelled => [
                ("Prepared", 2),
                ("Approved", 2),
                ("Submitted", 3),
                ("Confirmed", 0),
            ],
        };
        r.steps(format!("tm-op-steps-{ix}"), op_steps);
    }
}

fn push_requester_and_feeds_rows(r: &mut ViewRows<TmCmd>, i: &TaskmarketViewInput<'_>) {
    use TmCmd::*;
    r.act(
        "Post a Taskmarket task",
        concat!(
            "Draft through the Disclosure Firewall, optionally require Visa TAP on Tempo, ",
            "then approve with Owner Presence."
        ),
        ViewAction::ghost(
            "tm-toggle-post",
            pick(i.show_post_task, "Hide Post Form", "Post a Task"),
            false,
            TogglePostTask,
        ),
    );
    if i.show_post_task && i.has_post_inputs {
        r.slot(SLOT_POST_FORM);
    }
    r.acts(
        "Action queue & market events",
        format!(
            "{} queued · {} recent events",
            i.action_queue.len(),
            i.recent_events.len()
        ),
        vec![
            ViewAction::ghost(
                "tm-action-queue-btn",
                "Action Queue",
                i.blocked || i.op_busy || !i.wallet_configured,
                LoadActionQueue,
            ),
            ViewAction::ghost(
                "tm-poll-events-btn",
                "Poll Events",
                i.blocked || i.op_busy,
                PollEvents,
            ),
        ],
    );
    if i.show_queue_events {
        for (ix, item) in i.action_queue.iter().take(5).enumerate() {
            let (title, detail) = (
                end_truncate(&item.title, 48),
                end_truncate(&item.detail, 90),
            );
            if let Some(tid) = item.task_id.clone() {
                r.act(
                    title,
                    detail,
                    ViewAction::ghost(
                        format!("tm-queue-open-{ix}"),
                        "Open Task",
                        i.blocked || i.op_busy,
                        LookupTask(tid),
                    ),
                );
            } else {
                r.kv(format!("Queue · {title}"), detail, "");
            }
        }
        for ev in i.recent_events.iter().take(5) {
            r.kv(
                format!("Event · {}", ev.kind),
                ev.task_id.as_deref().unwrap_or("market"),
                "",
            );
        }
    }
}
