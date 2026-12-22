use super::pick;
use super::state::TaskDetailIntent::{Inspect, IsolatedChat};
use super::state::{Cx, TaskDetailIntent, WorkWorkbenchView, is_hex_id, task_url};
use super::taskmarket_ops::{chain_display_name, op_phase_label, prep_req};
use crate::router::cloud_settings_anchor;
use crate::spheres::shared_integration::open_external_url_confirm_dialog;
use crate::state::AppSession;
use cloak_core::taskmarket::{
    OpKind, OpPhase, StagedArtifact, TASKMARKET_NETWORKS, TaskmarketConfigPatch, task_link_target,
    validate_taskmarket_path_id,
};
use cloak_desktop_service::{TaskmarketTapAction, TaskmarketWalletSetup};
use cloak_ui_kit::{
    ActionBar, BreakUiMode,
    Btn::{self, Danger, Ghost, Primary},
    EmptyState, Format,
    NoticeTone::{InfoBlue, SecurityOrange},
    PostureBanner, Row, UiSurface,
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
        Format::bytes(art.size_bytes)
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
        return Some(TaskLookup::ReferenceCode {
            code: id.to_ascii_uppercase(),
            link_base,
        });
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
    text.contains("horizontal video")
        || text.contains("1920")
        || [".mp4", "mp4 format", "video/mp4", ".mov"]
            .iter()
            .any(|s| text.contains(*s))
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
    fn open_tm_external_url(&self, id: &'static str, url: String, w: &mut Window, cx: &mut App) {
        open_external_url_confirm_dialog(&self.service, self.window_id.clone(), id, url, w, cx);
    }

    pub(crate) fn render_taskmarket_panel_body(&self, s: &AppSession, cx: &mut Cx) -> Div {
        let (tm, wb) = (&self.tm, &self.tm.wb);
        let preview = self.break_ui_mode(cx) != BreakUiMode::Normal;
        let blocked = preview || s.locked || !self.is_network_allowed(s);
        let op_busy = preview || wb.op_slot.busy || wb.presence_busy;
        let mut top = UiSurface::col();
        if let Some(q) = &tm.pending_lookup_query {
            let (reason, offer_direct) = self.taskmarket_lookup_hint(s);
            let title = format!("Task lookup queued · {}", Format::middle_truncate(q, 42));
            let mut bar = ActionBar::new("tm-lookup-actions")
                .secondary(Btn::v_ghost(
                    "tm-retry",
                    "Retry",
                    Self::retry_taskmarket_lookup,
                    cx,
                ))
                .when(!s.locked && !self.is_network_allowed(s), |b| {
                    let anchor = cloud_settings_anchor(s.offline_session_enforced);
                    let cb = cx.listener(move |v, _, w, cx| v.open_global_settings(anchor, w, cx));
                    b.secondary(Btn::ghost("tm-settings", "Open Settings", cb))
                })
                .when(
                    (s.locked || self.is_network_allowed(s)) && offer_direct,
                    |b| {
                        b.secondary(Btn::v_ghost(
                            "tm-direct",
                            "Use Direct",
                            Self::use_direct_and_retry_lookup,
                            cx,
                        ))
                    },
                )
                .secondary(Btn::v_ghost(
                    "tm-dismiss",
                    "Dismiss",
                    Self::dismiss_taskmarket_lookup,
                    cx,
                ));
            bar = bar.compact(false);
            top = top
                .child(
                    PostureBanner::new(SecurityOrange, title)
                        .body(reason)
                        .render(cx),
                )
                .child(bar.render(cx));
        }
        if let Some(e) = &tm.highlighted_partial_error {
            top = top.child(PostureBanner::new(SecurityOrange, e.clone()).render(cx));
        }
        if let Some(r) = &tm.pending_detail_retry {
            let retry = Btn::primary(
                "tm-detail-retry-btn",
                "Retry",
                false,
                cx.listener(|v, _, w, cx| v.retry_pending_taskmarket_detail(w, cx)),
            );
            let banner = PostureBanner::new(
                SecurityOrange,
                format!("Full brief unavailable for {}", r.row.id),
            )
            .body(r.error.clone())
            .action(retry)
            .render(cx)
            .id("tm-detail-retry-banner");
            top = top.child(banner);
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

        rows.push(Row::view_action(
            "Highlighted tasks",
            tm.highlighted_summary(),
            (
                "tm-load-highlighted-btn",
                Format::pick(self.refresh_busy, "Loading…", "Load Highlighted"),
                Ghost,
                blocked || self.refresh_busy,
            ),
            Self::load_highlighted_tasks,
            cx,
        ));
        for (ix, hl) in tm.highlighted_rows.iter().enumerate() {
            let open = |id: String, label: &'static str, intent: TaskDetailIntent| {
                let row = hl.clone();
                Btn::ghost(
                    id,
                    label,
                    cx.listener(move |v, _, w, cx| {
                        v.open_taskmarket_row(row.clone(), intent.clone(), w, cx)
                    }),
                )
            };
            let mut bar =
                UiSurface::row_wrap().child(open(format!("tm-hl-select-{ix}"), "Inspect", Inspect));
            if !hl.flagged_untrusted && !s.locked {
                bar = bar.child(open(
                    format!("tm-hl-chat-{ix}"),
                    "Isolated Chat",
                    IsolatedChat,
                ));
            }
            let value = hl.formatted_value().unwrap_or_else(|| "Open".into());
            let sub = format!("{value} · {}", Format::end_truncate(&hl.subtitle, 56));
            rows.push(Row::sub(Format::end_truncate(&hl.title, 48), sub, bar, cx));
        }
        rows.push(Row::view_action(
            "Reconcile",
            "Reconcile dispatched or uncertain operations via GET /api/intents.",
            (
                "tm-reconcile-ops",
                "Inspect Reconcile",
                Ghost,
                blocked || op_busy,
            ),
            Self::batch_reconcile_active_tab,
            cx,
        ));
        top.child(UiSurface::group_rows("taskmarket-workflow-group", rows, cx))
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
            .map(|a| Format::middle_truncate(a, 16))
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
        let setup_summary = format!(
            "{state_label} · {} · {addr_label} · {} · {}",
            chain_display_name(chain_id),
            Format::pick(wb.has_legal_receipt(), "Legal accepted", "Legal pending"),
            Format::pick(
                self.tm.tap_ready,
                "TAP verified",
                Format::pick(self.tm.tap_pending, "TAP pending", "TAP not set up"),
            ),
        );
        let setup_bar = Btn::pair(
            Btn::v_ghost(
                "tm-refresh-snap",
                "Refresh",
                |v, cx| v.refresh_taskmarket_workbench(true, cx),
                cx,
            ),
            Btn::view(
                "tm-toggle-setup",
                Format::pick(wb.show_setup, "Hide Setup", "Setup & Wallet"),
                pick(wb.needs_onboarding(), Primary, Ghost),
                false,
                |v, cx| {
                    v.tm.wb.show_setup = !v.tm.wb.show_setup;
                    v.tm.wb.import_key_input = None;
                    cx.notify();
                },
                cx,
            ),
        );
        rows.push(Row::sub(
            "Taskmarket wallet & setup",
            setup_summary,
            setup_bar,
            cx,
        ));

        if !wb.show_setup {
            return;
        }
        let dis = s.locked || op_busy;
        let mut wallet_bar = UiSurface::bar().px_3().py_2().child(Btn::v_primary(
            "tm-create-wallet",
            Format::pick(
                wb.wallet_configured(),
                "Dedicated Wallet Ready",
                "Create Dedicated Wallet",
            ),
            dis || wb.wallet_configured(),
            |v, cx| v.tm_setup_wallet(TaskmarketWalletSetup::CreateDedicated, cx),
            cx,
        ));
        for (kind, addr) in &wb.cloak_wallets {
            let k = *kind;
            let lbl = format!(
                "Reuse {} ({})",
                k.title(),
                Format::middle_truncate(addr, 12)
            );
            wallet_bar = wallet_bar.child(Btn::view(
                format!("tm-reuse-wallet-{}", k.title().to_ascii_lowercase()),
                lbl,
                Ghost,
                dis,
                move |v, cx| v.tm_setup_wallet(TaskmarketWalletSetup::ReuseCloak(k), cx),
                cx,
            ));
        }
        wallet_bar = wallet_bar.child(Btn::of(
            "tm-toggle-import-key",
            Format::pick(wb.import_key_input.is_some(), "Hide Import", "Import Key…"),
            Ghost,
            dis,
            cx.listener(|v, _, w, cx| v.tm_toggle_import_key(w, cx)),
        ));
        rows.push(wallet_bar.into_any_element());

        if let Some(inp) = &wb.import_key_input {
            rows.push(
                UiSurface::bar()
                    .px_3()
                    .py_1()
                    .child(UiSurface::flex_input("tm-import-key-input", 180., inp, dis))
                    .child(Btn::v_primary(
                        "tm-import-key-submit",
                        "Seal Key",
                        dis,
                        Self::tm_import_wallet_from_input,
                        cx,
                    ))
                    .into_any_element(),
            );
        }

        let enabled = wb.is_enabled();
        let paused = wb.snapshot.as_ref().is_some_and(|sn| sn.config.paused);
        let mut net_bar = UiSurface::bar().px_3().py_2();
        for net in TASKMARKET_NETWORKS {
            let cid = net.chain_id;
            net_bar = net_bar.child(Btn::v_choice(
                format!("tm-chain-{cid}"),
                format!("{} ({})", net.display_name, net.token_symbol),
                cid == chain_id,
                move |v, cx| {
                    v.tm_update_config(
                        TaskmarketConfigPatch {
                            chain_id: Some(cid),
                            ..TaskmarketConfigPatch::default()
                        },
                        "Switched Taskmarket network.",
                        cx,
                    );
                },
                cx,
            ));
        }
        net_bar = net_bar
            .child(Btn::view(
                "tm-toggle-enable",
                Format::pick(enabled, "Disable Taskmarket", "Enable Taskmarket"),
                pick(enabled, Ghost, Primary),
                dis,
                move |v, cx| {
                    v.tm_update_config(
                        TaskmarketConfigPatch {
                            enabled: Some(!enabled),
                            ..TaskmarketConfigPatch::default()
                        },
                        Format::pick(enabled, "Taskmarket disabled.", "Taskmarket enabled."),
                        cx,
                    );
                },
                cx,
            ))
            .child(Btn::view(
                "tm-toggle-pause",
                Format::pick(paused, "Resume Earning", "Pause Earning"),
                Ghost,
                dis,
                move |v, cx| {
                    v.tm_update_config(
                        TaskmarketConfigPatch {
                            paused: Some(!paused),
                            ..TaskmarketConfigPatch::default()
                        },
                        Format::pick(paused, "Taskmarket resumed.", "Taskmarket paused."),
                        cx,
                    );
                },
                cx,
            ));
        rows.push(net_bar.into_any_element());

        let legal_bar = Btn::pair(
            Btn::view(
                "tm-load-legal",
                "Review Legal Terms",
                Ghost,
                blocked || op_busy,
                Self::tm_load_legal,
                cx,
            ),
            Btn::v_primary(
                "tm-accept-legal",
                "Sign & Accept Legal",
                blocked || op_busy || !wb.wallet_configured() || !wb.legal_confirmed,
                Self::tm_accept_legal,
                cx,
            ),
        );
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
        rows.push(Row::sub("Legal terms", legal_detail, legal_bar, cx));
        if wb.show_legal_text
            && let Some(doc) = &wb.legal_doc
        {
            rows.push(EmptyState::padded_quiet(
                Format::end_truncate(&doc.combined_markdown, 650),
                cx,
            ));
            let chk = UiSurface::checkbox(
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
        let mut tap_bar = UiSurface::row_wrap()
            .child(Btn::view(
                "tm-tap-status",
                "Check TAP",
                Ghost,
                blocked || op_busy,
                |v, cx| {
                    v.tm_run_tap(
                        TaskmarketTapAction::Status {
                            refresh_remote: true,
                        },
                        cx,
                    )
                },
                cx,
            ))
            .child(Btn::view(
                "tm-tap-enrol",
                "Start TAP Enrolment",
                Ghost,
                blocked || op_busy || !wb.wallet_configured(),
                |v, cx| v.tm_run_tap(TaskmarketTapAction::Enrol, cx),
                cx,
            ))
            .child(Btn::view(
                "tm-tap-poll",
                "Poll TAP",
                Ghost,
                blocked || op_busy,
                |v, cx| {
                    let sid =
                        v.tm.wb
                            .tap_status
                            .as_ref()
                            .and_then(|t| t.pending_session.as_ref())
                            .map(|p| p.session_id.clone());
                    v.tm_run_tap(TaskmarketTapAction::Poll { session_id: sid }, cx);
                },
                cx,
            ))
            .child(Btn::ghost(
                "tm-open-visa-tab",
                "Open Visa CLI Tab",
                cx.listener(|v, _, w, cx| v.tm_open_visa_cli(w, cx)),
            ));
        if let Some(url) = tap_verify_url
            && !blocked
        {
            tap_bar = tap_bar.child(Btn::primary(
                "tm-tap-open-url",
                "Open TAP Verification ↗",
                false,
                cx.listener(move |v, _, w, cx| {
                    v.open_tm_external_url("tm-tap-ext", url.clone(), w, cx)
                }),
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
        rows.push(Row::sub(
            "Visa TAP identity",
            Format::end_truncate(&tap_sub, 90),
            tap_bar,
            cx,
        ));

        let bal_sub = wb
            .balance
            .as_ref()
            .map(|b| {
                format!(
                    "{} {} · {} wei {}",
                    Format::usd_micros(b.stable_micro_usd),
                    b.stable_symbol,
                    b.native_wei,
                    b.native_symbol
                )
            })
            .unwrap_or_else(|| {
                "Step 1 of 2: Public transfer → Step 2 of 2: Shield into pool (required for privacy)."
                    .into()
            });
        let bal_bar = Btn::pair(
            Btn::view(
                "tm-refresh-balance",
                "Check Balance",
                Ghost,
                blocked || op_busy || !wb.wallet_configured(),
                Self::tm_refresh_balance,
                cx,
            ),
            Btn::ghost(
                "tm-deposit-private",
                "Deposit into Private Funds",
                cx.listener(|v, _, w, cx| v.tm_open_private_funds_deposit(w, cx)),
            ),
        );
        rows.push(Row::sub("Earnings & Private Funds", bal_sub, bal_bar, cx));

        if let (Some(addr_inp), Some(usd_inp)) = (&wb.withdraw_addr_input, &wb.withdraw_usd_input) {
            rows.push(
                UiSurface::bar()
                    .px_3()
                    .py_1()
                    .child(UiSurface::flex_input(
                        "tm-withdraw-addr",
                        160.,
                        addr_inp,
                        dis,
                    ))
                    .child(Input::new(usd_inp).id("tm-withdraw-usd").w(px(110.)))
                    .child(Btn::view(
                        "tm-pin-withdrawal",
                        "Pin Address",
                        Ghost,
                        dis,
                        Self::tm_pin_withdrawal,
                        cx,
                    ))
                    .child(Btn::view(
                        "tm-prepare-withdraw",
                        "Prepare Withdraw",
                        Ghost,
                        dis || !wb.wallet_configured(),
                        Self::tm_prepare_withdraw,
                        cx,
                    ))
                    .into_any_element(),
            );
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
        let (tm, wb) = (&self.tm, &self.tm.wb);
        let sel = self.selected_row(cx);
        if let Some(b) = sel.as_ref().and_then(|r| r.public_brief.as_ref()) {
            let mut links = UiSurface::row_wrap();
            if let Some(url) = b.web_url.clone().filter(|u| task_link_target(u).is_some()) {
                links = links.child(Btn::ghost(
                    "tm-web",
                    "Open on Taskmarket ↗",
                    cx.listener(move |v, _, w, cx| {
                        v.open_tm_external_url("tm-ext", url.clone(), w, cx)
                    }),
                ));
            }
            rows.push(Row::sub(
                "Selected task",
                b.summary_line(tm.tap_ready, tm.tap_pending),
                links,
                cx,
            ));
            if b.is_full_detail && !b.description.is_empty() {
                rows.push(Row::sub(
                    "Untrusted task brief",
                    Format::end_truncate(&b.description, 420),
                    div(),
                    cx,
                ));
                if brief_expects_video(&b.description) {
                    rows.push(EmptyState::padded_quiet(
                        "Video deliverable — save your .mp4 in the workspace folder \
                         (MP4 upload up to 500 MB; verify audio & duration before submitting).",
                        cx,
                    ));
                }
            }
        }
        let (disabled, hint) = tm.assignment_hint(sel.as_ref(), s.locked);
        rows.push(Row::action(
            "Assign to personal agent",
            hint,
            (
                "tm-launch-isolated-draft",
                "Open Isolated Local Chat",
                Primary,
                disabled,
            ),
            cx.listener(|v, _, w, cx| v.launch_selected_taskmarket_draft(w, cx)),
            cx,
        ));

        let Some(row) = &sel else {
            return;
        };
        rows.push(Row::view_action(
            "Detected local agents",
            Format::plural(tm.detected_tools.len(), "agent", "agents"),
            (
                "tm-scan",
                Format::pick(tm.tools_loaded, "Refresh Agents", "Scan Agents"),
                Ghost,
                tm.aux.busy || s.locked,
            ),
            |v, cx| v.refresh_taskmarket_tools(true, cx),
            cx,
        ));
        let assign = |label: String, tool: Option<String>| {
            let r = row.clone();
            let id = format!("tm-assign-{}", tool.as_deref().unwrap_or("other"));
            Btn::of(
                id,
                label,
                Ghost,
                tm.aux.busy || disabled,
                cx.listener(move |v, _, w, cx| {
                    v.assign_taskmarket_to_agent(r.clone(), tool.clone(), w, cx)
                }),
            )
        };
        let mut agents = UiSurface::bar().px_3().py_2();
        for tool in &tm.detected_tools {
            let status = Format::pick(tool.wired, "Wired", "Connect MCP");
            agents = agents.child(assign(
                format!("{} · {status}", tool.name),
                Some(tool.id.clone()),
            ));
        }
        rows.push(
            agents
                .child(assign("Prepare Workspace & Copy Brief".into(), None))
                .into_any_element(),
        );

        if let Some(h) = tm.handoff_for(row, s.locked) {
            let path = h.workspace_path.to_string_lossy();
            let mut copy = |label: &'static str, text: String| {
                Btn::v_ghost(
                    label,
                    label,
                    move |v, cx| v.copy_taskmarket_text(&text, cx),
                    cx,
                )
            };
            let mut bar = UiSurface::row_wrap();
            if let Some(cmd) = &h.shell_command {
                bar = bar.child(copy("Copy Command", cmd.clone()));
            }
            bar = bar
                .child(copy("Copy Prompt", h.prompt_seed.clone()))
                .child(copy("Copy Path", path.to_string()));
            if !h.wired && h.tool_id.is_some() {
                bar = bar.child(Btn::ghost(
                    "tm-connect",
                    "Connect in Apps",
                    cx.listener(|v, _, w, cx| v.connect_taskmarket_agent(w, cx)),
                ));
            }
            rows.push(Row::sub(
                format!("{} · {}", h.tool_name, Format::middle_truncate(&path, 64)),
                h.preview(),
                bar,
                cx,
            ));
            rows.push(EmptyState::padded_quiet(
                "Cloak prepared the isolated workspace and never runs agents automatically.",
                cx,
            ));
            if h.requires_tap && !h.tap_ready {
                rows.push(
                    PostureBanner::new(
                        SecurityOrange,
                        "Visa TAP verification is not active yet — complete TAP setup on Tempo before submitting.",
                    )
                    .padded(cx),
                );
            }
        }

        let (tid, dis) = (row.id.clone(), s.locked || op_busy);
        let tid_btn = |id: &'static str,
                       label: SharedString,
                       kind: Btn,
                       off: bool,
                       f: fn(&mut Self, String, &mut Cx),
                       cx: &mut Cx| {
            let t = tid.clone();
            Btn::view(
                id,
                label,
                kind,
                off,
                move |v: &mut Self, cx| f(v, t.clone(), cx),
                cx,
            )
        };
        let simple_op =
            |id: &'static str, label: &'static str, kind: OpKind, off: bool, cx: &mut Cx| {
                let t = tid.clone();
                Btn::view(
                    id,
                    label,
                    Ghost,
                    off,
                    move |v: &mut Self, cx| {
                        v.tm_prepare_op(prep_req(kind, Some(t.clone()), json!({}), 25_000), cx)
                    },
                    cx,
                )
            };
        let staged_ids = wb.selected_artifact_ids(&tid);
        let stage_bar = UiSurface::row_wrap()
            .child(tid_btn(
                "tm-scan-workspace",
                "Scan Workspace".into(),
                Ghost,
                dis,
                Self::tm_scan_workspace,
                cx,
            ))
            .child(tid_btn(
                "tm-pick-file",
                "Pick & Stage File…".into(),
                Ghost,
                dis,
                Self::tm_pick_and_stage_file,
                cx,
            ))
            .child(tid_btn(
                "tm-prepare-submit",
                format!("Prepare Submit ({})", staged_ids.len()).into(),
                Primary,
                dis || staged_ids.is_empty() || row.flagged_untrusted,
                Self::tm_prepare_submit_work,
                cx,
            ));
        let stage_sub = Format::pick(
            staged_ids.is_empty(),
            "Scan workspace or pick a deliverable (.mp4 up to 500 MB, .json, .md, .zip) to stage & check.",
            "Staging the same file again replaces its selected revision.",
        );
        rows.push(Row::sub(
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
            rows.push(Row::view_action(
                art.file_name.clone(),
                file_revision(art),
                (format!("tm-remove-{id}"), "Remove", Ghost, dis),
                move |v, cx| {
                    v.tm.wb.unselect_artifact(&id);
                    cx.notify();
                },
                cx,
            ));
        }

        if wb.workspace_task_id.as_deref() == Some(tid.as_str()) {
            for (ix, file) in wb.workspace_files.iter().take(6).enumerate() {
                let (path, tid_c) = (PathBuf::from(&file.full_path), tid.clone());
                rows.push(Row::view_action(
                    Format::middle_truncate(&file.relative_path, 48),
                    format!("{} · {}", file.mime_type, Format::bytes(file.size_bytes)),
                    (
                        format!("tm-stage-ws-{ix}"),
                        Format::pick(file.already_staged, "Re-Stage", "Stage & Check"),
                        Ghost,
                        dis,
                    ),
                    move |v, cx| v.tm_stage_file(tid_c.clone(), path.clone(), cx),
                    cx,
                ));
            }
        }

        let flagged_dis = dis || row.flagged_untrusted;
        let worker_actions = UiSurface::bar()
            .px_3()
            .py_1()
            .when_some(wb.bid_usd_input.clone(), |el, inp| {
                el.child(Input::new(&inp).id("tm-bid-usd-input").w(px(120.)))
            })
            .when_some(wb.pitch_note_input.clone(), |el, inp| {
                el.child(UiSurface::flex_input(
                    "tm-pitch-note-input",
                    150.,
                    &inp,
                    dis,
                ))
            })
            .child(simple_op(
                "tm-prepare-claim",
                "Prepare Claim",
                OpKind::ClaimTask,
                flagged_dis,
                cx,
            ))
            .child(tid_btn(
                "tm-prepare-bid",
                "Prepare Bid".into(),
                Ghost,
                flagged_dis,
                Self::tm_prepare_bid,
                cx,
            ))
            .child(tid_btn(
                "tm-prepare-pitch",
                "Prepare Pitch".into(),
                Ghost,
                flagged_dis,
                Self::tm_prepare_pitch,
                cx,
            ))
            .child(tid_btn(
                "tm-load-subs",
                "Submissions".into(),
                Ghost,
                blocked || op_busy,
                Self::tm_load_submissions,
                cx,
            ));
        rows.push(worker_actions.into_any_element());

        if wb.show_submissions && wb.submissions_task_id.as_deref() == Some(tid.as_str()) {
            let unwind_bar = Btn::pair(
                simple_op(
                    "tm-prepare-settle",
                    "Prepare Settle",
                    OpKind::SettleTask,
                    dis,
                    cx,
                ),
                simple_op(
                    "tm-prepare-refund",
                    "Prepare Refund",
                    OpKind::RefundExpired,
                    dis,
                    cx,
                ),
            );
            rows.push(Row::sub(
                format!("Task submissions ({})", wb.submissions.len()),
                "Inspect submissions in quarantine before accepting (pays worker for this task).",
                unwind_bar,
                cx,
            ));
            for (ix, sub_row) in wb.submissions.iter().take(8).enumerate() {
                let (sid, worker) = (
                    sub_row.submission_id.clone(),
                    sub_row.worker_address.clone(),
                );
                let (tid_i, tid_a, tid_r) = (tid.clone(), tid.clone(), tid.clone());
                let (sid_i, sid_a) = (sid.clone(), sid.clone());
                let sbar = UiSurface::row_wrap()
                    .child(Btn::view(
                        format!("tm-sub-inspect-{ix}"),
                        "Inspect",
                        Ghost,
                        blocked || op_busy,
                        move |v: &mut Self, cx| {
                            v.tm_inspect_submission(tid_i.clone(), sid_i.clone(), cx)
                        },
                        cx,
                    ))
                    .child(Btn::v_primary(
                        format!("tm-sub-accept-{ix}"),
                        "Accept (Pay Worker)",
                        dis,
                        move |v: &mut Self, cx| {
                            let mut req = prep_req(
                                OpKind::AcceptSubmission,
                                Some(tid_a.clone()),
                                json!({ "submissionId": sid_a }),
                                25_000,
                            );
                            req.worker_address = worker.clone();
                            req.submission_id = Some(sid_a.clone());
                            v.tm_prepare_op(req, cx);
                        },
                        cx,
                    ))
                    .child(Btn::view(
                        format!("tm-sub-reject-{ix}"),
                        "Reject",
                        Danger,
                        dis,
                        move |v: &mut Self, cx| {
                            let mut req = prep_req(
                                OpKind::RejectSubmission,
                                Some(tid_r.clone()),
                                json!({ "submissionId": sid }),
                                25_000,
                            );
                            req.submission_id = Some(sid.clone());
                            v.tm_prepare_op(req, cx);
                        },
                        cx,
                    ));
                let w_lbl = sub_row
                    .worker_address
                    .as_deref()
                    .map(|a| Format::middle_truncate(a, 16))
                    .unwrap_or_else(|| "unknown worker".into());
                let title = sub_row
                    .reference_code
                    .as_deref()
                    .unwrap_or(&sub_row.submission_id);
                rows.push(Row::sub(
                    format!(
                        "{} · {}",
                        Format::middle_truncate(title, 20),
                        sub_row.status
                    ),
                    format!("Worker {w_lbl}"),
                    sbar,
                    cx,
                ));
            }
            if let Some(rep) = &wb.quarantined_report {
                let clean = rep.all_hashes_matched
                    && rep.all_checks_passed
                    && rep.safety_reasons.is_empty();
                let msg = format!(
                    "Quarantined {} · {} file(s) · hashes {} · checks {} · {}",
                    Format::middle_truncate(&rep.submission_id, 16),
                    rep.files.len(),
                    Format::pick(rep.all_hashes_matched, "OK", "MISMATCH"),
                    Format::pick(rep.all_checks_passed, "OK", "FAILED"),
                    rep.safety_risk_level
                );
                rows.push(
                    PostureBanner::new(pick(clean, InfoBlue, SecurityOrange), msg).padded(cx),
                );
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
            let (oid, aid) = (op.op_id, op.artifact_id.clone());
            let summary = if op.approval_summary.trim().is_empty() {
                format!("{:?}", op.kind)
            } else {
                op.approval_summary.clone()
            };
            let mut bar = UiSurface::row_wrap();
            match op.phase {
                OpPhase::Prepared | OpPhase::Approved => {
                    let mut missing_file = false;
                    if op.kind == OpKind::SubmitWork {
                        for id in op.effective_artifact_ids() {
                            if let Some(art) = snap.artifacts.iter().find(|a| a.artifact_id == id) {
                                rows.push(Row::sub(
                                    format!("Submit {}", art.file_name),
                                    file_revision(art),
                                    div(),
                                    cx,
                                ));
                            } else {
                                missing_file = true;
                                rows.push(EmptyState::padded_quiet(
                                    "A file is unavailable. Cancel and prepare the submission again.",
                                    cx,
                                ));
                            }
                        }
                    }
                    let s_approve = summary.clone();
                    bar = bar
                        .child(Btn::v_primary(
                            format!("tm-op-approve-{ix}"),
                            Format::pick(
                                op.phase == OpPhase::Approved,
                                "Execute Now",
                                "Approve & Execute",
                            ),
                            blocked || op_busy || missing_file,
                            move |v, cx| {
                                v.tm_approve_and_execute_op(oid, aid.clone(), s_approve.clone(), cx)
                            },
                            cx,
                        ))
                        .child(Btn::view(
                            format!("tm-op-cancel-{ix}"),
                            "Cancel",
                            Danger,
                            s.locked || op_busy,
                            move |v, cx| v.tm_cancel_op(oid, cx),
                            cx,
                        ));
                }
                OpPhase::Reconciling
                | OpPhase::Dispatched
                | OpPhase::PaymentSigned
                | OpPhase::ChallengeRequested => {
                    bar = bar.child(Btn::v_primary(
                        format!("tm-op-reconcile-{ix}"),
                        "Reconcile",
                        blocked || op_busy,
                        move |v, cx| v.tm_reconcile_op(oid, cx),
                        cx,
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
                format!(" · max {}", Format::usd_micros(op.approved_max_micro_usd))
            } else {
                String::new()
            };
            let sub = format!(
                "{} · {}{by}{cost}",
                op_phase_label(op.phase),
                Format::end_truncate(&op.exact_effect, 72)
            );
            rows.push(Row::sub(Format::end_truncate(&summary, 52), sub, bar, cx));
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
        rows.push(Row::view_action(
            "Post a Taskmarket task",
            "Draft locally through the Disclosure Firewall, then approve with Owner Presence.",
            (
                "tm-toggle-post",
                Format::pick(wb.show_post_task, "Hide Post Form", "Post a Task"),
                Ghost,
                false,
            ),
            |v, cx| {
                v.tm.wb.show_post_task = !v.tm.wb.show_post_task;
                cx.notify();
            },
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
            let modes = UiSurface::bar().px_3().py_1().children(
                ["bounty", "claim", "auction", "pitch"].iter().map(|&m| {
                    Btn::v_choice(
                        format!("tm-post-mode-{m}"),
                        m,
                        wb.effective_post_mode() == m,
                        move |v, cx| {
                            v.tm.wb.post_mode = m;
                            cx.notify();
                        },
                        cx,
                    )
                }),
            );
            let form = UiSurface::col()
                .px_3()
                .py_2()
                .child(Input::new(ti).id("tm-post-title"))
                .child(div().id("tm-post-desc").child(Textarea::new(di)))
                .child(
                    UiSurface::bar()
                        .child(UiSurface::flex_input("tm-post-tags", 140., tgi, false))
                        .child(Input::new(ri).id("tm-post-reward").w(px(130.))),
                )
                .child(Input::new(pi).id("tm-post-private-terms"))
                .child(modes)
                .child(UiSurface::bar().child(Btn::v_primary(
                    "tm-draft-prepare-task",
                    "Validate & Prepare Create Task",
                    s.locked || op_busy || !wb.wallet_configured(),
                    Self::tm_draft_and_prepare_task,
                    cx,
                )));
            rows.push(form.into_any_element());
        }

        let feed_bar = Btn::pair(
            Btn::view(
                "tm-action-queue-btn",
                "Action Queue",
                Ghost,
                blocked || op_busy || !wb.wallet_configured(),
                Self::tm_load_action_queue,
                cx,
            ),
            Btn::view(
                "tm-poll-events-btn",
                "Poll Events",
                Ghost,
                blocked || op_busy,
                Self::tm_poll_events,
                cx,
            ),
        );
        rows.push(Row::sub(
            "Action queue & market events",
            format!(
                "{} queued · {} recent events",
                wb.action_queue.len(),
                wb.recent_events.len()
            ),
            feed_bar,
            cx,
        ));
        if wb.show_queue_events {
            for (ix, item) in wb.action_queue.iter().take(5).enumerate() {
                let (title, detail) = (
                    Format::end_truncate(&item.title, 48),
                    Format::end_truncate(&item.detail, 90),
                );
                if let Some(tid) = item.task_id.clone() {
                    rows.push(Row::view_action(
                        title,
                        detail,
                        (
                            format!("tm-queue-open-{ix}"),
                            "Open Task",
                            Ghost,
                            blocked || op_busy,
                        ),
                        move |v, cx| v.run_taskmarket_lookup_or_queue(tid.clone(), cx),
                        cx,
                    ));
                } else {
                    rows.push(EmptyState::padded_quiet(
                        format!("Queue · {title}: {detail}"),
                        cx,
                    ));
                }
            }
            for ev in wb.recent_events.iter().take(5) {
                rows.push(EmptyState::padded_quiet(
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
