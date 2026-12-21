use super::state::TaskDetailIntent::{Inspect, IsolatedChat};
use super::state::{Cx, TaskDetailIntent, WorkWorkbenchView, is_hex_id, task_url};
use super::taskmarket_ops::{chain_display_name, op_phase_label};
use crate::router::cloud_settings_anchor;
use crate::state::AppSession;
use cloak_core::taskmarket::{
    OpKind, OpPhase, PrepareOpRequest, StagedArtifact, TASKMARKET_NETWORKS, TaskmarketConfigPatch,
    task_link_target, validate_taskmarket_path_id,
};
use cloak_desktop_service::{TaskmarketTapAction, TaskmarketWalletSetup};
use cloak_ui_kit::{
    BreakUiMode,
    Btn::{Danger, Ghost, Primary},
    NoticeTone::{InfoBlue, SecurityOrange},
    act_btn, action_row, banner, btn, choice_btn, col, end_truncate, format_bytes,
    format_usd_micros, grouped_rows, human_plural, labeled_checkbox, middle_truncate,
    notice_banner, padded_notice, padded_quiet, pick, row_sub, row_wrap, v_ghost, v_row_btn,
    wrap_bar,
};
use gpui_kit::component::input::{Input, Textarea};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use serde_json::json;
use std::path::PathBuf;

fn file_revision(art: &StagedArtifact) -> String {
    let revision = art.artifact_id.chars().take(8).collect::<String>();
    let hash = art.frozen_sha256.chars().take(12).collect::<String>();
    format!(
        "Revision {revision} · SHA-256 {hash}… · {}",
        format_bytes(art.size_bytes)
    )
}

pub(crate) enum TaskLookup {
    DirectId {
        id: String,
        link_base: Option<&'static str>,
        canonical_url: Option<String>,
    },
    ReferenceCode {
        code: String,
        link_base: Option<&'static str>,
    },
}

impl TaskLookup {
    pub(crate) fn display_label(&self) -> &str {
        match self {
            Self::DirectId { id, .. } => id,
            Self::ReferenceCode { code, .. } => code,
        }
    }

    pub(crate) fn canonical_input(&self) -> String {
        match self {
            Self::DirectId {
                canonical_url, id, ..
            } => canonical_url.as_ref().unwrap_or(id).clone(),
            Self::ReferenceCode { code, link_base } => {
                link_base.map_or_else(|| code.clone(), |base| task_url(base, code))
            }
        }
    }

    pub(crate) fn matches_row(&self, row_id: &str, ref_code: Option<&str>) -> bool {
        let value = match self {
            Self::DirectId { .. } => Some(row_id),
            Self::ReferenceCode { .. } => ref_code,
        };
        value.is_some_and(|v| v.eq_ignore_ascii_case(self.display_label()))
    }
}

pub(crate) fn extract_task_lookup(raw: &str) -> Option<TaskLookup> {
    let is_code = |s: &str| {
        (8..=24).contains(&s.len())
            && s.get(..4).is_some_and(|p| p.eq_ignore_ascii_case("TSK-"))
            && s[4..].bytes().all(|b| b.is_ascii_alphanumeric())
    };
    let mut tokens = raw
        .split_whitespace()
        .flat_map(|s| s.split("]("))
        .map(|w| w.trim_matches(|c: char| "()[]<>\"',.;!?:".contains(c)));
    let link = tokens.clone().find_map(|t| {
        let page = t.strip_prefix("https://").unwrap_or(t);
        let (host, path) = page.split_once("/tasks/")?;
        let host = host.strip_prefix("www.").unwrap_or(host);
        let net = TASKMARKET_NETWORKS
            .iter()
            .find(|n| n.web_origin.strip_prefix("https://") == Some(host))?;
        let path = path.split(['?', '#']).next()?.trim_end_matches('/');
        let (id, tab) = path.split_once('/').unwrap_or((path, ""));
        match tab {
            "" | "submissions" | "brief" | "entries" | "activity" | "bids" | "pitches" => Some((
                validate_taskmarket_path_id("taskId", id).ok()?,
                Some(net.api_base_url),
            )),
            _ => None,
        }
    });
    let (id, link_base) = link.or_else(|| {
        let bare = tokens
            .clone()
            .find(|s| is_code(s))
            .or_else(|| tokens.find(|s| is_hex_id(s)))?;
        Some((bare, None))
    })?;
    if is_code(id) {
        let code = id.to_ascii_uppercase();
        return Some(TaskLookup::ReferenceCode { code, link_base });
    }
    let mut id = id.to_owned();
    if is_hex_id(&id) {
        id.make_ascii_lowercase();
    }
    let canonical_url = link_base.map(|base| task_url(base, &id));
    Some(TaskLookup::DirectId {
        id,
        link_base,
        canonical_url,
    })
}

pub(crate) struct TaskmarketAgentHandoff {
    pub task_id: String,
    pub reference_code: Option<String>,
    pub tool_id: Option<String>,
    pub tool_name: String,
    pub workspace_path: PathBuf,
    pub shell_command: Option<String>,
    pub prompt_seed: String,
    pub is_gui: bool,
    pub wired: bool,
    pub requires_tap: bool,
    pub tap_ready: bool,
    pub free_submission: bool,
    pub expects_video: bool,
}

pub(crate) fn brief_expects_video(description: &str) -> bool {
    let text = description.to_ascii_lowercase();
    let formats = [".mp4", "mp4 format", "video/mp4", ".mov"];
    text.contains("horizontal video")
        || text.contains("1920")
        || formats.iter().any(|s| text.contains(*s))
}

pub(crate) fn format_expiry_short(secs: i64) -> String {
    match secs {
        ..=0 => "Expired".into(),
        1..60 => "<1m left".into(),
        60..3600 => format!("{}m left", secs / 60),
        3600..86400 => format!("{}h left", secs / 3600),
        _ => format!("{}d left", secs / 86400),
    }
}

impl WorkWorkbenchView {
    pub(crate) fn render_taskmarket_panel_body(&self, s: &AppSession, cx: &mut Cx) -> Div {
        let tm = &self.tm;
        let wb = &tm.wb;
        let preview = self.break_ui_mode(cx) != BreakUiMode::Normal;
        let blocked = preview || s.locked || !self.is_network_allowed(s);
        let op_busy = preview || wb.op_slot.busy || wb.presence_busy;
        let mut top = col();
        if let Some(q) = &tm.pending_lookup_query {
            let title = format!("Task lookup queued · {}", middle_truncate(q, 42));
            let (reason, offer_direct) = self.taskmarket_lookup_hint(s);
            let note = banner(SecurityOrange, title, reason, cx);
            let retry = v_ghost("tm-retry", "Retry", Self::retry_taskmarket_lookup, cx);
            let mut bar = wrap_bar().child(retry);
            if !s.locked && !self.is_network_allowed(s) {
                let anchor = cloud_settings_anchor(s.offline_session_enforced);
                let cb = cx.listener(move |v, _, w, cx| v.open_global_settings(anchor, w, cx));
                bar = bar.child(act_btn("tm-settings", "Open Settings", Ghost, cb));
            } else if offer_direct {
                let direct = Self::use_direct_and_retry_lookup;
                bar = bar.child(v_ghost("tm-direct", "Use Direct", direct, cx));
            }
            let dismiss = v_ghost("tm-dismiss", "Dismiss", Self::dismiss_taskmarket_lookup, cx);
            top = top.child(note).child(bar.child(dismiss));
        }
        if let Some(e) = &tm.highlighted_partial_error {
            top = top.child(notice_banner(SecurityOrange, e.clone(), None, cx));
        }
        if let Some(r) = &tm.pending_detail_retry {
            let title = format!("Full brief unavailable for {}", r.row.id);
            let cb = cx.listener(|v, _, w, cx| v.retry_pending_taskmarket_detail(w, cx));
            let retry = act_btn("tm-detail-retry-btn", "Retry", Primary, cb);
            let note = banner(SecurityOrange, title, r.error.clone(), cx);
            let bar = wrap_bar().id("tm-detail-retry-banner");
            top = top.child(bar.child(note).child(retry));
        }

        let mut rows = Vec::new();
        if !preview {
            self.push_setup_rows(&mut rows, s, blocked, op_busy, cx);
        }
        self.push_selected_task_rows(&mut rows, s, blocked, op_busy, cx);
        if !preview {
            self.push_operations_rows(&mut rows, s, blocked, op_busy, cx);
            self.push_requester_and_feeds_rows(&mut rows, s, blocked, op_busy, cx);
        }

        let label = pick(self.refresh_busy, "Loading…", "Load Highlighted");
        let busy = blocked || self.refresh_busy;
        let load = ("tm-load-highlighted-btn", label, Ghost, busy);
        let count = tm.highlighted_summary();
        rows.push(v_row_btn(
            "Highlighted tasks",
            count,
            load,
            Self::load_highlighted_tasks,
            cx,
        ));
        for (ix, hl) in tm.highlighted_rows.iter().enumerate() {
            let open = |id: String, label: &'static str, intent: TaskDetailIntent| {
                let row = hl.clone();
                let cb = cx.listener(move |v, _, w, cx| {
                    v.open_taskmarket_row(row.clone(), intent.clone(), w, cx)
                });
                act_btn(id, label, Ghost, cb)
            };
            let inspect = open(format!("tm-hl-select-{ix}"), "Inspect", Inspect);
            let mut bar = row_wrap().child(inspect);
            if !hl.flagged_untrusted && !s.locked {
                let chat = open(format!("tm-hl-chat-{ix}"), "Isolated Chat", IsolatedChat);
                bar = bar.child(chat);
            }
            let value = hl.formatted_value().unwrap_or_else(|| "Open".into());
            let sub = format!("{value} · {}", end_truncate(&hl.subtitle, 56));
            rows.push(row_sub(end_truncate(&hl.title, 48), sub, bar, cx));
        }
        let rec = (
            "tm-reconcile-ops",
            "Inspect Reconcile",
            Ghost,
            blocked || op_busy,
        );
        let summary = "Reconcile dispatched or uncertain operations via GET /api/intents.";
        rows.push(v_row_btn(
            "Reconcile",
            summary,
            rec,
            Self::batch_reconcile_active_tab,
            cx,
        ));
        top.child(grouped_rows("taskmarket-workflow-group", rows, cx))
    }

    fn push_setup_rows(
        &self,
        rows: &mut Vec<AnyElement>,
        s: &AppSession,
        blocked: bool,
        op_busy: bool,
        cx: &mut Cx,
    ) {
        let wb = &self.tm.wb;
        let chain_id = wb.active_chain_id();
        let addr_label = wb
            .snapshot
            .as_ref()
            .and_then(|sn| sn.wallet_status.wallet_address.as_deref())
            .map(|a| middle_truncate(a, 16))
            .unwrap_or_else(|| "No wallet".into());
        let state_label = if !wb.wallet_configured() {
            "Wallet setup needed"
        } else if !wb.is_enabled() {
            "Disabled"
        } else if wb.snapshot.as_ref().is_some_and(|sn| sn.config.paused) {
            "Paused"
        } else {
            "Ready"
        };
        let legal_lbl = pick(wb.has_legal_receipt(), "Legal accepted", "Legal pending");
        let tap_lbl = pick(
            self.tm.tap_ready,
            "TAP verified",
            pick(self.tm.tap_pending, "TAP pending", "TAP not set up"),
        );
        let setup_summary = format!(
            "{state_label} · {} · {addr_label} · {legal_lbl} · {tap_lbl}",
            chain_display_name(chain_id)
        );
        let toggle_lbl = pick(wb.show_setup, "Hide Setup", "Setup & Wallet");
        let setup_bar = row_wrap()
            .child(v_ghost(
                "tm-refresh-snap",
                "Refresh",
                |v, cx| v.refresh_taskmarket_workbench(true, cx),
                cx,
            ))
            .child(act_btn(
                "tm-toggle-setup",
                toggle_lbl,
                if wb.needs_onboarding() {
                    Primary
                } else {
                    Ghost
                },
                cx.listener(|v, _, _, cx| {
                    v.tm.wb.show_setup = !v.tm.wb.show_setup;
                    v.tm.wb.import_key_input = None;
                    cx.notify();
                }),
            ));
        rows.push(row_sub(
            "Taskmarket wallet & setup",
            setup_summary,
            setup_bar,
            cx,
        ));

        if !wb.show_setup {
            return;
        }
        let mut wallet_bar = wrap_bar().px_3().py_2();
        wallet_bar = wallet_bar.child(btn(
            "tm-create-wallet",
            pick(
                wb.wallet_configured(),
                "Dedicated Wallet Ready",
                "Create Dedicated Wallet",
            ),
            Primary,
            s.locked || op_busy || wb.wallet_configured(),
            cx.listener(|v, _, _, cx| {
                v.tm_setup_wallet(TaskmarketWalletSetup::CreateDedicated, cx)
            }),
        ));
        for (kind, addr) in &wb.cloak_wallets {
            let k = *kind;
            let lbl = format!("Reuse {} ({})", k.title(), middle_truncate(addr, 12));
            wallet_bar = wallet_bar.child(btn(
                format!("tm-reuse-wallet-{}", k.title().to_ascii_lowercase()),
                lbl,
                Ghost,
                s.locked || op_busy,
                cx.listener(move |v, _, _, cx| {
                    v.tm_setup_wallet(TaskmarketWalletSetup::ReuseCloak(k), cx)
                }),
            ));
        }
        wallet_bar = wallet_bar.child(btn(
            "tm-toggle-import-key",
            pick(wb.import_key_input.is_some(), "Hide Import", "Import Key…"),
            Ghost,
            s.locked || op_busy,
            cx.listener(|v, _, w, cx| v.tm_toggle_import_key(w, cx)),
        ));
        rows.push(wallet_bar.into_any_element());

        if let Some(inp) = &wb.import_key_input {
            let bar = wrap_bar()
                .px_3()
                .py_1()
                .child(
                    Input::new(inp)
                        .id("tm-import-key-input")
                        .flex_1()
                        .min_w(px(180.)),
                )
                .child(btn(
                    "tm-import-key-submit",
                    "Seal Key",
                    Primary,
                    s.locked || op_busy,
                    cx.listener(|v, _, _, cx| v.tm_import_wallet_from_input(cx)),
                ));
            rows.push(bar.into_any_element());
        }

        let enabled = wb.is_enabled();
        let paused = wb.snapshot.as_ref().is_some_and(|sn| sn.config.paused);
        let mut net_bar = wrap_bar().px_3().py_2();
        for net in TASKMARKET_NETWORKS {
            let cid = net.chain_id;
            let active = cid == chain_id;
            let lbl = format!("{} ({})", net.display_name, net.token_symbol);
            net_bar = net_bar.child(choice_btn(
                format!("tm-chain-{cid}"),
                lbl,
                active,
                cx.listener(move |v, _, _, cx| {
                    v.tm_update_config(
                        TaskmarketConfigPatch {
                            chain_id: Some(cid),
                            ..TaskmarketConfigPatch::default()
                        },
                        "Switched Taskmarket network.",
                        cx,
                    );
                }),
            ));
        }
        net_bar = net_bar
            .child(btn(
                "tm-toggle-enable",
                pick(enabled, "Disable Taskmarket", "Enable Taskmarket"),
                if enabled { Ghost } else { Primary },
                s.locked || op_busy,
                cx.listener(move |v, _, _, cx| {
                    v.tm_update_config(
                        TaskmarketConfigPatch {
                            enabled: Some(!enabled),
                            ..TaskmarketConfigPatch::default()
                        },
                        pick(enabled, "Taskmarket disabled.", "Taskmarket enabled."),
                        cx,
                    );
                }),
            ))
            .child(btn(
                "tm-toggle-pause",
                pick(paused, "Resume Earning", "Pause Earning"),
                Ghost,
                s.locked || op_busy,
                cx.listener(move |v, _, _, cx| {
                    v.tm_update_config(
                        TaskmarketConfigPatch {
                            paused: Some(!paused),
                            ..TaskmarketConfigPatch::default()
                        },
                        pick(paused, "Taskmarket resumed.", "Taskmarket paused."),
                        cx,
                    );
                }),
            ));
        rows.push(net_bar.into_any_element());

        let legal_bar = row_wrap()
            .child(btn(
                "tm-load-legal",
                "Review Legal Terms",
                Ghost,
                blocked || op_busy,
                cx.listener(|v, _, _, cx| v.tm_load_legal(cx)),
            ))
            .child(btn(
                "tm-accept-legal",
                "Sign & Accept Legal",
                Primary,
                blocked || op_busy || !wb.wallet_configured() || !wb.legal_confirmed,
                cx.listener(|v, _, _, cx| v.tm_accept_legal(cx)),
            ));
        let legal_detail = wb
            .legal_doc
            .as_ref()
            .map(|d| {
                format!(
                    "Bundle {} · {} sections",
                    d.bundle_version,
                    d.sections.len()
                )
            })
            .unwrap_or_else(|| {
                "Review & sign Taskmarket terms before paid or verified writes.".into()
            });
        rows.push(row_sub("Legal terms", legal_detail, legal_bar, cx));
        if wb.show_legal_text
            && let Some(doc) = &wb.legal_doc
        {
            rows.push(padded_quiet(end_truncate(&doc.combined_markdown, 650), cx));
            let chk = labeled_checkbox(
                "tm-legal-confirm-chk",
                "I reviewed the combined Taskmarket terms and want to sign acceptance with my wallet.",
                wb.legal_confirmed,
                s.locked,
                cx.listener(|v, checked: &bool, _, cx| {
                    v.tm.wb.legal_confirmed = *checked;
                    cx.notify();
                }),
            );
            rows.push(div().px_3().py_1().child(chk).into_any_element());
        }

        let tap_verify_url = wb
            .tap_status
            .as_ref()
            .and_then(|t| t.pending_session.as_ref())
            .map(|p| p.verification_url.clone())
            .filter(|u| u.starts_with("https://"));
        let mut tap_bar = row_wrap()
            .child(btn(
                "tm-tap-status",
                "Check TAP",
                Ghost,
                blocked || op_busy,
                cx.listener(|v, _, _, cx| {
                    v.tm_run_tap(
                        TaskmarketTapAction::Status {
                            refresh_remote: true,
                        },
                        cx,
                    )
                }),
            ))
            .child(btn(
                "tm-tap-enrol",
                "Start TAP Enrolment",
                Ghost,
                blocked || op_busy || !wb.wallet_configured(),
                cx.listener(|v, _, _, cx| v.tm_run_tap(TaskmarketTapAction::Enrol, cx)),
            ))
            .child(btn(
                "tm-tap-poll",
                "Poll TAP",
                Ghost,
                blocked || op_busy,
                cx.listener(|v, _, _, cx| {
                    let sid =
                        v.tm.wb
                            .tap_status
                            .as_ref()
                            .and_then(|t| t.pending_session.as_ref())
                            .map(|p| p.session_id.clone());
                    v.tm_run_tap(TaskmarketTapAction::Poll { session_id: sid }, cx);
                }),
            ))
            .child(act_btn(
                "tm-open-visa-tab",
                "Open Visa CLI Tab",
                Ghost,
                cx.listener(|v, _, w, cx| v.tm_open_visa_cli(w, cx)),
            ));
        if let Some(url) = tap_verify_url
            && !blocked
        {
            let open = move |_: &ClickEvent, _: &mut Window, cx: &mut App| cx.open_url(&url);
            tap_bar = tap_bar.child(act_btn(
                "tm-tap-open-url",
                "Open TAP Verification ↗",
                Primary,
                open,
            ));
        }
        let tap_sub = wb
            .tap_status
            .as_ref()
            .and_then(|t| {
                t.pending_session
                    .as_ref()
                    .filter(|p| !p.verification_url.is_empty())
                    .map(|p| format!("Enrolment {}: {}", p.status, p.verification_url))
                    .or_else(|| t.wallet_verification_state.clone())
            })
            .unwrap_or_else(|| "Tempo TAP verification for TAP-verified bounties.".into());
        rows.push(row_sub(
            "Visa TAP identity",
            end_truncate(&tap_sub, 90),
            tap_bar,
            cx,
        ));

        let bal_sub = wb
            .balance
            .as_ref()
            .map(|b| {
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
        let bal_bar = row_wrap()
            .child(btn(
                "tm-refresh-balance",
                "Check Balance",
                Ghost,
                blocked || op_busy || !wb.wallet_configured(),
                cx.listener(|v, _, _, cx| v.tm_refresh_balance(cx)),
            ))
            .child(act_btn(
                "tm-deposit-private",
                "Deposit into Private Funds",
                Ghost,
                cx.listener(|v, _, w, cx| v.tm_open_private_funds_deposit(w, cx)),
            ));
        rows.push(row_sub("Earnings & Private Funds", bal_sub, bal_bar, cx));

        if let (Some(addr_inp), Some(usd_inp)) = (&wb.withdraw_addr_input, &wb.withdraw_usd_input) {
            let wbar = wrap_bar()
                .px_3()
                .py_1()
                .child(
                    Input::new(addr_inp)
                        .id("tm-withdraw-addr")
                        .flex_1()
                        .min_w(px(160.)),
                )
                .child(Input::new(usd_inp).id("tm-withdraw-usd").w(px(110.)))
                .child(btn(
                    "tm-pin-withdrawal",
                    "Pin Address",
                    Ghost,
                    s.locked || op_busy,
                    cx.listener(|v, _, _, cx| v.tm_pin_withdrawal(cx)),
                ))
                .child(btn(
                    "tm-prepare-withdraw",
                    "Prepare Withdraw",
                    Ghost,
                    s.locked || op_busy || !wb.wallet_configured(),
                    cx.listener(|v, _, _, cx| v.tm_prepare_withdraw(cx)),
                ));
            rows.push(wbar.into_any_element());
        }
    }

    fn push_selected_task_rows(
        &self,
        rows: &mut Vec<AnyElement>,
        s: &AppSession,
        blocked: bool,
        op_busy: bool,
        cx: &mut Cx,
    ) {
        let tm = &self.tm;
        let wb = &tm.wb;
        let sel = self.selected_row(cx);
        if let Some(b) = sel.as_ref().and_then(|r| r.public_brief.as_ref()) {
            let mut links = row_wrap();
            if let Some(url) = b.web_url.clone().filter(|u| task_link_target(u).is_some()) {
                let open = cx.listener(move |v, _, w, cx| {
                    crate::spheres::shared_integration::open_external_url_confirm_dialog(
                        &v.service,
                        v.window_id.clone(),
                        "tm-ext",
                        url.clone(),
                        w,
                        cx,
                    );
                });
                links = links.child(act_btn("tm-web", "Open on Taskmarket ↗", Ghost, open));
            }
            let summary = b.summary_line(tm.tap_ready, tm.tap_pending);
            rows.push(row_sub("Selected task", summary, links, cx));
            if b.is_full_detail && !b.description.is_empty() {
                let preview = end_truncate(&b.description, 420);
                rows.push(row_sub("Untrusted task brief", preview, div(), cx));
                if brief_expects_video(&b.description) {
                    let note = "Video deliverable — save your .mp4 in the workspace folder \
                                (MP4 upload up to 500 MB; verify audio & duration before submitting).";
                    rows.push(padded_quiet(note, cx));
                }
            }
        }
        let (disabled, hint) = tm.assignment_hint(sel.as_ref(), s.locked);
        let cb = cx.listener(|v, _, w, cx| v.launch_selected_taskmarket_draft(w, cx));
        let chat = (
            "tm-launch-isolated-draft",
            "Open Isolated Local Chat",
            Primary,
            disabled,
        );
        rows.push(action_row("Assign to personal agent", hint, chat, cb, cx));

        let Some(row) = &sel else {
            return;
        };
        let label = pick(tm.tools_loaded, "Refresh Agents", "Scan Agents");
        let scan = ("tm-scan", label, Ghost, tm.aux.busy || s.locked);
        let refresh = |v: &mut Self, cx: &mut Cx| v.refresh_taskmarket_tools(true, cx);
        let count = human_plural(tm.detected_tools.len(), "agent", "agents");
        rows.push(v_row_btn("Detected local agents", count, scan, refresh, cx));
        let assign = |label: String, tool: Option<String>| {
            let row = row.clone();
            let id = format!("tm-assign-{}", tool.as_deref().unwrap_or("other"));
            let cb = cx.listener(move |v, _, w, cx| {
                v.assign_taskmarket_to_agent(row.clone(), tool.clone(), w, cx);
            });
            btn(id, label, Ghost, tm.aux.busy || disabled, cb)
        };
        let mut agents = wrap_bar().px_3().py_2();
        for tool in &tm.detected_tools {
            let status = pick(tool.wired, "Wired", "Connect MCP");
            let label = format!("{} · {status}", tool.name);
            agents = agents.child(assign(label, Some(tool.id.clone())));
        }
        let other = assign("Prepare Workspace & Copy Brief".into(), None);
        rows.push(agents.child(other).into_any_element());

        if let Some(h) = tm.handoff_for(row, s.locked) {
            let path = h.workspace_path.to_string_lossy();
            let mut bar = row_wrap();
            let copy = |label: &'static str, text: String| {
                let cb = cx.listener(move |v, _, _, cx| v.copy_taskmarket_text(&text, cx));
                act_btn(label, label, Ghost, cb)
            };
            if let Some(cmd) = &h.shell_command {
                bar = bar.child(copy("Copy Command", cmd.clone()));
            }
            bar = bar.child(copy("Copy Prompt", h.prompt_seed.clone()));
            bar = bar.child(copy("Copy Path", path.to_string()));
            if !h.wired && h.tool_id.is_some() {
                let cb = cx.listener(|v, _, w, cx| v.connect_taskmarket_agent(w, cx));
                bar = bar.child(act_btn("tm-connect", "Connect in Apps", Ghost, cb));
            }
            let title = format!("{} · {}", h.tool_name, middle_truncate(&path, 64));
            rows.push(row_sub(title, h.preview(), bar, cx));
            rows.push(padded_quiet(
                "Cloak prepared the isolated workspace and never runs agents automatically.",
                cx,
            ));
            if h.requires_tap && !h.tap_ready {
                let note = "Visa TAP verification is not active yet — complete TAP setup on Tempo before submitting.";
                rows.push(padded_notice(SecurityOrange, note, None, cx));
            }
        }

        let tid = row.id.clone();
        let staged_ids = wb.selected_artifact_ids(&tid);
        let stage_bar = row_wrap()
            .child(btn(
                "tm-scan-workspace",
                "Scan Workspace",
                Ghost,
                s.locked || op_busy,
                cx.listener({
                    let tid = tid.clone();
                    move |v, _, _, cx| v.tm_scan_workspace(tid.clone(), cx)
                }),
            ))
            .child(btn(
                "tm-pick-file",
                "Pick & Stage File…",
                Ghost,
                s.locked || op_busy,
                cx.listener({
                    let tid = tid.clone();
                    move |v, _, _, cx| v.tm_pick_and_stage_file(tid.clone(), cx)
                }),
            ))
            .child(btn(
                "tm-prepare-submit",
                format!("Prepare Submit ({})", staged_ids.len()),
                Primary,
                s.locked || op_busy || staged_ids.is_empty() || row.flagged_untrusted,
                cx.listener({
                    let tid = tid.clone();
                    move |v, _, _, cx| v.tm_prepare_submit_work(tid.clone(), cx)
                }),
            ));
        let stage_sub = if staged_ids.is_empty() {
            "Scan workspace or pick a deliverable (.mp4 up to 500 MB, .json, .md, .zip) to stage & check.".into()
        } else {
            "Staging the same file again replaces its selected revision.".to_owned()
        };
        rows.push(row_sub(
            "Deliverables & submission",
            stage_sub,
            stage_bar,
            cx,
        ));
        for id in staged_ids {
            let Some(art) = wb
                .snapshot
                .as_ref()
                .and_then(|snap| snap.artifacts.iter().find(|a| a.artifact_id == id))
            else {
                continue;
            };
            let remove = btn(
                format!("tm-remove-{id}"),
                "Remove",
                Ghost,
                s.locked || op_busy,
                cx.listener(move |v, _, _, cx| {
                    v.tm.wb.unselect_artifact(&id);
                    cx.notify();
                }),
            );
            rows.push(row_sub(
                art.file_name.clone(),
                file_revision(art),
                remove,
                cx,
            ));
        }

        if wb.workspace_task_id.as_deref() == Some(tid.as_str()) {
            for (ix, file) in wb.workspace_files.iter().take(6).enumerate() {
                let path = PathBuf::from(&file.full_path);
                let tid_c = tid.clone();
                let act = btn(
                    format!("tm-stage-ws-{ix}"),
                    pick(file.already_staged, "Re-Stage", "Stage & Check"),
                    Ghost,
                    s.locked || op_busy,
                    cx.listener(move |v, _, _, cx| {
                        v.tm_stage_file(tid_c.clone(), path.clone(), cx)
                    }),
                );
                let sub = format!("{} · {}", file.mime_type, format_bytes(file.size_bytes));
                rows.push(row_sub(
                    middle_truncate(&file.relative_path, 48),
                    sub,
                    act,
                    cx,
                ));
            }
        }

        let worker_actions = wrap_bar()
            .px_3()
            .py_1()
            .when_some(wb.bid_usd_input.clone(), |el, inp| {
                el.child(Input::new(&inp).id("tm-bid-usd-input").w(px(120.)))
            })
            .when_some(wb.pitch_note_input.clone(), |el, inp| {
                el.child(
                    Input::new(&inp)
                        .id("tm-pitch-note-input")
                        .flex_1()
                        .min_w(px(150.)),
                )
            })
            .child(btn(
                "tm-prepare-claim",
                "Prepare Claim",
                Ghost,
                s.locked || op_busy || row.flagged_untrusted,
                cx.listener({
                    let tid = tid.clone();
                    move |v, _, _, cx| {
                        v.tm_prepare_op(
                            PrepareOpRequest {
                                kind: OpKind::ClaimTask,
                                task_id: Some(tid.clone()),
                                worker_address: None,
                                submission_id: None,
                                artifact_id: None,
                                artifact_ids: Vec::new(),
                                body: json!({}),
                                escrow_micro_usd: 0,
                                fee_ceiling_micro_usd: 25_000,
                            },
                            cx,
                        );
                    }
                }),
            ))
            .child(btn(
                "tm-prepare-bid",
                "Prepare Bid",
                Ghost,
                s.locked || op_busy || row.flagged_untrusted,
                cx.listener({
                    let tid = tid.clone();
                    move |v, _, _, cx| v.tm_prepare_bid(tid.clone(), cx)
                }),
            ))
            .child(btn(
                "tm-prepare-pitch",
                "Prepare Pitch",
                Ghost,
                s.locked || op_busy || row.flagged_untrusted,
                cx.listener({
                    let tid = tid.clone();
                    move |v, _, _, cx| v.tm_prepare_pitch(tid.clone(), cx)
                }),
            ))
            .child(btn(
                "tm-load-subs",
                "Submissions",
                Ghost,
                blocked || op_busy,
                cx.listener({
                    let tid = tid.clone();
                    move |v, _, _, cx| v.tm_load_submissions(tid.clone(), cx)
                }),
            ));
        rows.push(worker_actions.into_any_element());

        if wb.show_submissions && wb.submissions_task_id.as_deref() == Some(tid.as_str()) {
            let unwind_bar = row_wrap()
                .child(btn(
                    "tm-prepare-settle",
                    "Prepare Settle",
                    Ghost,
                    s.locked || op_busy,
                    cx.listener({
                        let tid = tid.clone();
                        move |v, _, _, cx| {
                            v.tm_prepare_op(
                                PrepareOpRequest {
                                    kind: OpKind::SettleTask,
                                    task_id: Some(tid.clone()),
                                    worker_address: None,
                                    submission_id: None,
                                    artifact_id: None,
                                    artifact_ids: Vec::new(),
                                    body: json!({}),
                                    escrow_micro_usd: 0,
                                    fee_ceiling_micro_usd: 25_000,
                                },
                                cx,
                            );
                        }
                    }),
                ))
                .child(btn(
                    "tm-prepare-refund",
                    "Prepare Refund",
                    Ghost,
                    s.locked || op_busy,
                    cx.listener({
                        let tid = tid.clone();
                        move |v, _, _, cx| {
                            v.tm_prepare_op(
                                PrepareOpRequest {
                                    kind: OpKind::RefundExpired,
                                    task_id: Some(tid.clone()),
                                    worker_address: None,
                                    submission_id: None,
                                    artifact_id: None,
                                    artifact_ids: Vec::new(),
                                    body: json!({}),
                                    escrow_micro_usd: 0,
                                    fee_ceiling_micro_usd: 25_000,
                                },
                                cx,
                            );
                        }
                    }),
                ));
            rows.push(row_sub(
                format!("Task submissions ({})", wb.submissions.len()),
                "Inspect submissions in quarantine before accepting (pays worker for this task).",
                unwind_bar,
                cx,
            ));
            for (ix, sub_row) in wb.submissions.iter().take(8).enumerate() {
                let sid = sub_row.submission_id.clone();
                let worker = sub_row.worker_address.clone();
                let tid_i = tid.clone();
                let tid_a = tid.clone();
                let tid_r = tid.clone();
                let sbar = row_wrap()
                    .child(btn(
                        format!("tm-sub-inspect-{ix}"),
                        "Inspect",
                        Ghost,
                        blocked || op_busy,
                        cx.listener({
                            let sid = sid.clone();
                            move |v, _, _, cx| {
                                v.tm_inspect_submission(tid_i.clone(), sid.clone(), cx)
                            }
                        }),
                    ))
                    .child(btn(
                        format!("tm-sub-accept-{ix}"),
                        "Accept (Pay Worker)",
                        Primary,
                        s.locked || op_busy,
                        cx.listener({
                            let sid = sid.clone();
                            let worker = worker.clone();
                            move |v, _, _, cx| {
                                v.tm_prepare_op(
                                    PrepareOpRequest {
                                        kind: OpKind::AcceptSubmission,
                                        task_id: Some(tid_a.clone()),
                                        worker_address: worker.clone(),
                                        submission_id: Some(sid.clone()),
                                        artifact_id: None,
                                        artifact_ids: Vec::new(),
                                        body: json!({ "submissionId": sid }),
                                        escrow_micro_usd: 0,
                                        fee_ceiling_micro_usd: 25_000,
                                    },
                                    cx,
                                );
                            }
                        }),
                    ))
                    .child(btn(
                        format!("tm-sub-reject-{ix}"),
                        "Reject",
                        Danger,
                        s.locked || op_busy,
                        cx.listener(move |v, _, _, cx| {
                            v.tm_prepare_op(
                                PrepareOpRequest {
                                    kind: OpKind::RejectSubmission,
                                    task_id: Some(tid_r.clone()),
                                    worker_address: None,
                                    submission_id: Some(sid.clone()),
                                    artifact_id: None,
                                    artifact_ids: Vec::new(),
                                    body: json!({ "submissionId": sid }),
                                    escrow_micro_usd: 0,
                                    fee_ceiling_micro_usd: 25_000,
                                },
                                cx,
                            );
                        }),
                    ));
                let w_lbl = sub_row
                    .worker_address
                    .as_deref()
                    .map(|a| middle_truncate(a, 16))
                    .unwrap_or_else(|| "unknown worker".into());
                let title = sub_row
                    .reference_code
                    .as_deref()
                    .unwrap_or(&sub_row.submission_id);
                rows.push(row_sub(
                    format!("{} · {}", middle_truncate(title, 20), sub_row.status),
                    format!("Worker {w_lbl}"),
                    sbar,
                    cx,
                ));
            }
            if let Some(rep) = &wb.quarantined_report {
                let tone = if rep.all_hashes_matched
                    && rep.all_checks_passed
                    && rep.safety_reasons.is_empty()
                {
                    InfoBlue
                } else {
                    SecurityOrange
                };
                let msg = format!(
                    "Quarantined {} · {} file(s) · hashes {} · checks {} · {}",
                    middle_truncate(&rep.submission_id, 16),
                    rep.files.len(),
                    pick(rep.all_hashes_matched, "OK", "MISMATCH"),
                    pick(rep.all_checks_passed, "OK", "FAILED"),
                    rep.safety_risk_level
                );
                rows.push(padded_notice(tone, msg, None, cx));
            }
        }
    }

    fn push_operations_rows(
        &self,
        rows: &mut Vec<AnyElement>,
        s: &AppSession,
        blocked: bool,
        op_busy: bool,
        cx: &mut Cx,
    ) {
        let Some(snap) = &self.tm.wb.snapshot else {
            return;
        };
        if snap.operations.is_empty() {
            return;
        }
        let mut ops: Vec<_> = snap.operations.iter().rev().take(8).collect();
        if let Some(focused) = self.tm.wb.focused_op_id {
            if let Some(pos) = ops.iter().position(|o| o.op_id == focused) {
                let item = ops.remove(pos);
                ops.insert(0, item);
            } else if let Some(item) = snap.operations.iter().find(|o| o.op_id == focused) {
                ops.insert(0, item);
                ops.truncate(8);
            }
        }
        for (ix, op) in ops.into_iter().enumerate() {
            let oid = op.op_id;
            let aid = op.artifact_id.clone();
            let summary = if op.approval_summary.trim().is_empty() {
                format!("{:?}", op.kind)
            } else {
                op.approval_summary.clone()
            };
            let mut bar = row_wrap();
            match op.phase {
                OpPhase::Prepared | OpPhase::Approved => {
                    let mut missing_file = false;
                    if op.kind == OpKind::SubmitWork {
                        for id in op.effective_artifact_ids() {
                            if let Some(art) = snap.artifacts.iter().find(|a| a.artifact_id == id) {
                                rows.push(row_sub(
                                    format!("Submit {}", art.file_name),
                                    file_revision(art),
                                    div(),
                                    cx,
                                ));
                            } else {
                                missing_file = true;
                                rows.push(padded_quiet("A file is unavailable. Cancel and prepare the submission again.", cx));
                            }
                        }
                    }
                    let s_approve = summary.clone();
                    let act_lbl = pick(
                        op.phase == OpPhase::Approved,
                        "Execute Now",
                        "Approve & Execute",
                    );
                    bar = bar
                        .child(btn(
                            format!("tm-op-approve-{ix}"),
                            act_lbl,
                            Primary,
                            blocked || op_busy || missing_file,
                            cx.listener(move |v, _, _, cx| {
                                v.tm_approve_and_execute_op(
                                    oid,
                                    aid.clone(),
                                    s_approve.clone(),
                                    cx,
                                );
                            }),
                        ))
                        .child(btn(
                            format!("tm-op-cancel-{ix}"),
                            "Cancel",
                            Danger,
                            s.locked || op_busy,
                            cx.listener(move |v, _, _, cx| v.tm_cancel_op(oid, cx)),
                        ));
                }
                OpPhase::Reconciling
                | OpPhase::Dispatched
                | OpPhase::PaymentSigned
                | OpPhase::ChallengeRequested => {
                    bar = bar.child(btn(
                        format!("tm-op-reconcile-{ix}"),
                        "Reconcile",
                        Primary,
                        blocked || op_busy,
                        cx.listener(move |v, _, _, cx| v.tm_reconcile_op(oid, cx)),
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
            let sub = format!(
                "{} · {}{by}{cost}",
                op_phase_label(op.phase),
                end_truncate(&op.exact_effect, 72)
            );
            rows.push(row_sub(end_truncate(&summary, 52), sub, bar, cx));
        }
    }

    fn push_requester_and_feeds_rows(
        &self,
        rows: &mut Vec<AnyElement>,
        s: &AppSession,
        blocked: bool,
        op_busy: bool,
        cx: &mut Cx,
    ) {
        let wb = &self.tm.wb;
        let post_btn = act_btn(
            "tm-toggle-post",
            pick(wb.show_post_task, "Hide Post Form", "Post a Task"),
            Ghost,
            cx.listener(|v, _, _, cx| {
                v.tm.wb.show_post_task = !v.tm.wb.show_post_task;
                cx.notify();
            }),
        );
        rows.push(row_sub(
            "Post a Taskmarket task",
            "Draft locally through the Disclosure Firewall, then approve with Owner Presence.",
            post_btn,
            cx,
        ));
        if wb.show_post_task
            && let (Some(ti), Some(di), Some(tgi), Some(ri), Some(pi)) = (
                &wb.post_title_input,
                &wb.post_desc_input,
                &wb.post_tags_input,
                &wb.post_reward_input,
                &wb.post_private_terms_input,
            )
        {
            let modes = wrap_bar().px_3().py_1().children(
                ["bounty", "claim", "auction", "pitch"].iter().map(|&m| {
                    choice_btn(
                        format!("tm-post-mode-{m}"),
                        m,
                        wb.effective_post_mode() == m,
                        cx.listener(move |v, _, _, cx| {
                            v.tm.wb.post_mode = m;
                            cx.notify();
                        }),
                    )
                }),
            );
            let form = col()
                .px_3()
                .py_2()
                .gap_2()
                .child(Input::new(ti).id("tm-post-title"))
                .child(div().id("tm-post-desc").child(Textarea::new(di)))
                .child(
                    wrap_bar()
                        .child(Input::new(tgi).id("tm-post-tags").flex_1().min_w(px(140.)))
                        .child(Input::new(ri).id("tm-post-reward").w(px(130.))),
                )
                .child(Input::new(pi).id("tm-post-private-terms"))
                .child(modes)
                .child(wrap_bar().child(btn(
                    "tm-draft-prepare-task",
                    "Validate & Prepare Create Task",
                    Primary,
                    s.locked || op_busy || !wb.wallet_configured(),
                    cx.listener(|v, _, _, cx| v.tm_draft_and_prepare_task(cx)),
                )));
            rows.push(form.into_any_element());
        }

        let feed_bar = row_wrap()
            .child(btn(
                "tm-action-queue-btn",
                "Action Queue",
                Ghost,
                blocked || op_busy || !wb.wallet_configured(),
                cx.listener(|v, _, _, cx| v.tm_load_action_queue(cx)),
            ))
            .child(btn(
                "tm-poll-events-btn",
                "Poll Events",
                Ghost,
                blocked || op_busy,
                cx.listener(|v, _, _, cx| v.tm_poll_events(cx)),
            ));
        let feed_sub = format!(
            "{} queued · {} recent events",
            wb.action_queue.len(),
            wb.recent_events.len()
        );
        rows.push(row_sub(
            "Action queue & market events",
            feed_sub,
            feed_bar,
            cx,
        ));
        if wb.show_queue_events {
            for (ix, item) in wb.action_queue.iter().take(5).enumerate() {
                if let Some(tid) = item.task_id.clone() {
                    let act = btn(
                        format!("tm-queue-open-{ix}"),
                        "Open Task",
                        Ghost,
                        blocked || op_busy,
                        cx.listener(move |v, _, _, cx| {
                            v.run_taskmarket_lookup_or_queue(tid.clone(), cx);
                        }),
                    );
                    rows.push(row_sub(
                        end_truncate(&item.title, 48),
                        end_truncate(&item.detail, 90),
                        act,
                        cx,
                    ));
                } else {
                    rows.push(padded_quiet(
                        format!(
                            "Queue · {}: {}",
                            end_truncate(&item.title, 48),
                            end_truncate(&item.detail, 90)
                        ),
                        cx,
                    ));
                }
            }
            for ev in wb.recent_events.iter().take(5) {
                rows.push(padded_quiet(
                    format!(
                        "Event · {} ({})",
                        ev.kind,
                        ev.task_id.as_deref().unwrap_or("market")
                    ),
                    cx,
                ));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        TaskLookup, brief_expects_video, extract_task_lookup, format_expiry_short, task_link_target,
    };
    use cloak_core::taskmarket::{TASKMARKET_PROD_BASE_URL, TASKMARKET_TESTNET_BASE_URL};

    const ID: &str = "0x3355c6c7e4e48397645376045440d3777f35eb6c15516067c53e5083e37049b6";
    const URL: &str = "https://taskmarket.dev/tasks/0x3355c6c7e4e48397645376045440d3777f35eb6c15516067c53e5083e37049b6";
    const CODE: &str = "TSK-TGQWSNYY";

    #[test]
    fn pasted_links_take_priority_and_round_trip_through_the_strict_validator() {
        for input in [
            URL.to_owned(),
            format!("https://taskmarket.dev/tasks/{}", ID.to_uppercase()),
            format!("https://www.taskmarket.dev/tasks/{ID}/submissions?sort=latest#entry"),
            format!("taskmarket.dev/tasks/{ID}."),
            format!("($200 OUSD · {URL})"),
            format!(
                "Calling all animators! {CODE}\nMake a video for $200 OUSD. Apply here: {URL}."
            ),
            format!("[{CODE}]({URL}/brief/)"),
        ] {
            let lookup = extract_task_lookup(&input).unwrap();
            assert_eq!(lookup.canonical_input(), URL, "{input}");
            assert_eq!(lookup.display_label(), ID);
            assert!(lookup.matches_row(&ID.to_uppercase(), None));
            assert_eq!(
                task_link_target(&lookup.canonical_input()),
                Some((TASKMARKET_PROD_BASE_URL, ID.into()))
            );
        }
    }

    #[test]
    fn bare_hex_does_not_pin_an_origin() {
        for input in [ID.to_owned(), ID.to_uppercase(), format!("Look up <{ID}>.")] {
            assert!(matches!(extract_task_lookup(&input),
                Some(TaskLookup::DirectId { id, link_base: None, canonical_url: None }) if id == ID));
        }
    }

    #[test]
    fn short_codes_match_exactly_and_preserve_a_link_origin() {
        for input in [
            "tsk-tgqwsnyy",
            "New $200 OUSD bounty!\nEnter now (TSK-TGQWSNYY).",
        ] {
            let lookup = extract_task_lookup(input).unwrap();
            assert_eq!(lookup.canonical_input(), CODE);
            assert!(lookup.matches_row(ID, Some("tsk-tgqwsnyy")));
            assert!(!lookup.matches_row(ID, Some("TSK-TGQWSNYYX")));
            assert!(!lookup.matches_row(ID, None));
        }
        for (host, base) in [
            ("taskmarket.dev", TASKMARKET_PROD_BASE_URL),
            (
                "testnet-market.daydreams.systems",
                TASKMARKET_TESTNET_BASE_URL,
            ),
        ] {
            let url = format!("https://{host}/tasks/{CODE}");
            let lookup = extract_task_lookup(&url).unwrap();
            assert_eq!(lookup.canonical_input(), url);
            assert!(
                matches!(lookup, TaskLookup::ReferenceCode { code, link_base: Some(b) } if b == base && code == CODE)
            );
        }
    }

    #[test]
    fn unrelated_text_and_unsafe_links_are_not_lookups() {
        for input in [
            format!("http://taskmarket.dev/tasks/{ID}"),
            format!("https://evil.com/tasks/{ID}"),
            format!("https://foo@taskmarket.dev/tasks/{ID}"),
            format!("https://taskmarket.dev:443/tasks/{ID}"),
            format!("{URL}/garbage"),
            format!("{URL}/entries/extra"),
            "animate podcast".into(),
            "TSK-123".into(),
            "TSK-123456789012345678901".into(),
            "TSK-🦀".into(),
            ID[..65].to_owned(),
        ] {
            assert!(extract_task_lookup(&input).is_none(), "{input}");
        }
    }

    #[test]
    fn video_and_expiry_hints() {
        assert!(brief_expects_video("Submit a 1920×1080 .MP4 with audio"));
        assert!(brief_expects_video("Provide a horizontal video"));
        assert!(!brief_expects_video("Write a podcast transcript"));
        for (seconds, expected) in [
            (-1, "Expired"),
            (0, "Expired"),
            (59, "<1m left"),
            (720, "12m left"),
            (18_001, "5h left"),
            (345_600, "4d left"),
        ] {
            assert_eq!(format_expiry_short(seconds), expected);
        }
    }
}
