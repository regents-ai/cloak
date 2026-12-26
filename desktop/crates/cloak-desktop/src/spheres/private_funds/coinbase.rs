//! Native GPUI `Money → Coinbase for Agents` (Device Login & Agent Guardrails) workspace.
//!
//! Guides users top-to-bottom: install `@coinbase/coinbase-cli`, sign in via interactive terminal
//! Device Login (`coinbase env live --login`), inspect live Spot balances & `agent-controls` spend
//! limits, and review/approve agent-proposed Spot orders or x402 payments with OS owner presence.

use chrono::Utc;
use cloak_core::coinbase_cli::{
    COINBASE_CONNECTIONS_URL, COINBASE_DEFAULT_ENV, COINBASE_DOCS_URL, COINBASE_INSTALL_CMD,
    CoinbaseAuthState, CoinbaseProposalStatus, CoinbaseWorkspaceSnapshot, device_login_command,
};
use cloak_desktop_service::domains::coinbase::CoinbaseJob;
use cloak_desktop_service::domains::wallet_review::private_funds_policy::PrivateFundsRailId;
use cloak_ui_kit::{
    BreakUiMode, Btn, FormPageBuilder, Format, NoticeTone, Row, StatusPill, UiSurface,
};
use gpui_kit::*;

use crate::spheres::shared_integration::external_url_btn;
use crate::workspace::WorkspaceWindow;

use super::models::{PrivateListRow, mask_if_shielded, sanitize_untrusted as clean};
use super::rail_panels::RailPanel;
use super::shell::defer_pf;
use super::state::{PrivateFundsUiState as State, with_window_state};

#[derive(Clone, Default)]
pub(super) struct CoinbasePanelState {
    pub snapshot: Option<CoinbaseWorkspaceSnapshot>,
    pub snapshot_requested: bool,
    pub status_seq: Option<u64>,
    pub action_seq: Option<u64>,
    pub last_checked: Option<String>,
    pub last_notice: Option<String>,
    pub last_error: Option<String>,
}

impl CoinbasePanelState {
    pub(super) fn cancel_in_flight(&mut self) {
        (self.status_seq, self.action_seq) = (None, None);
    }

    pub(super) fn teardown(&mut self, hard: bool) {
        self.cancel_in_flight();
        if hard {
            *self = Self::default();
        } else {
            self.snapshot_requested = false;
            if let Some(s) = &mut self.snapshot {
                s.balances.clear();
                s.agent_controls = None;
                s.live_fetched = false;
            }
        }
    }
}

pub(super) fn coinbase_balance_rows(st: &State, hidden: bool) -> Vec<PrivateListRow> {
    let Some(snap) = st.coinbase.snapshot.as_ref() else {
        return Vec::new();
    };
    let mut rows = Vec::new();
    for b in &snap.balances {
        let mut sub = vec![clean(&b.name)];
        if b.hold != "0" && !b.hold.is_empty() {
            sub.push(format!("Hold: {}", mask_if_shielded(&b.hold, hidden)));
        }
        if let Some(stk) = b.staked.as_deref() {
            sub.push(format!("Staked: {}", mask_if_shielded(stk, hidden)));
        }
        let val = format!("{} {}", b.available, b.currency);
        rows.push(PrivateListRow {
            id: format!("coinbase-bal-{}", b.currency),
            primary: clean(&b.currency),
            secondary: sub.join(" · "),
            trailing_value: mask_if_shielded(&val, hidden),
            status_label: "Spot".into(),
            status_tone: NoticeTone::LiveGreen,
            action_label: None,
            action_payload: None,
        });
    }
    rows
}

fn auth_badge(st: &CoinbaseAuthState) -> (&'static str, NoticeTone) {
    match st {
        CoinbaseAuthState::DeviceLoginActive { .. } => ("Device Login", NoticeTone::LiveGreen),
        CoinbaseAuthState::CdpKeyActive { .. } => ("API Key", NoticeTone::InfoBlue),
        CoinbaseAuthState::NotSignedIn => ("Sign in needed", NoticeTone::SecurityOrange),
        CoinbaseAuthState::DeviceLoginInterrupted { .. } => {
            ("Reconnect", NoticeTone::SecurityOrange)
        }
        CoinbaseAuthState::NotInstalled => ("Not installed", NoticeTone::Neutral),
        CoinbaseAuthState::Error { .. } => ("Status error", NoticeTone::ErrorRed),
    }
}

fn proposal_badge(st: CoinbaseProposalStatus) -> (&'static str, NoticeTone) {
    match st {
        CoinbaseProposalStatus::PendingOwnerApproval => {
            ("Needs approval", NoticeTone::SecurityOrange)
        }
        CoinbaseProposalStatus::Executing => ("Executing", NoticeTone::InfoBlue),
        CoinbaseProposalStatus::Executed => ("Executed", NoticeTone::LiveGreen),
        CoinbaseProposalStatus::OutcomeUnknown => ("Outcome unknown", NoticeTone::ErrorRed),
        CoinbaseProposalStatus::Failed => ("Rejected", NoticeTone::ErrorRed),
        CoinbaseProposalStatus::Denied => ("Declined", NoticeTone::Neutral),
    }
}

impl WorkspaceWindow {
    pub(super) fn coinbase_job(
        &self,
        job: CoinbaseJob,
        user_initiated: bool,
        cx: &mut Context<Self>,
    ) {
        let is_refresh = matches!(job, CoinbaseJob::Refresh { .. });
        let require_online = matches!(
            job,
            CoinbaseJob::Refresh { fetch_live: true }
                | CoinbaseJob::ExecuteProposal { .. }
                | CoinbaseJob::Logout {
                    forget_local: false
                }
        );
        let slot: fn(&mut CoinbasePanelState) -> &mut Option<u64> = if is_refresh {
            |c| &mut c.status_seq
        } else {
            |c| &mut c.action_seq
        };
        let (seq, (ui, sgen, epoch)) = with_window_state(cx, &self.window_id, |s| {
            let seq = s.next_async_seq();
            let c = &mut s.coinbase;
            *slot(c) = Some(seq);
            c.snapshot_requested |= is_refresh;
            c.last_error = None;
            if user_initiated && is_refresh {
                c.last_notice = Some("Checking Coinbase CLI status…".into());
            }
            (seq, s.wallet_read_scope())
        });
        cx.notify();
        let svc = self.service.clone();
        cx.spawn(async move |weak, cx| {
            let result = smol::unblock(move || svc.coinbase_job(job, sgen, epoch)).await;
            let _ = weak.update(cx, |this, cx| {
                let stale = if require_online {
                    this.pf_posture_stale(sgen, epoch)
                } else {
                    !this.service.snapshot().is_ok_and(|n| {
                        !n.locked && n.service_generation == sgen && n.policy_epoch == epoch
                    })
                };
                let checked = Utc::now().format("%H:%M:%S UTC").to_string();
                this.pf_update(cx, |s| {
                    let c = &mut s.coinbase;
                    if s.ui_generation != ui || *slot(c) != Some(seq) {
                        return;
                    }
                    *slot(c) = None;
                    if stale {
                        return;
                    }
                    match result {
                        Err(e) => {
                            c.last_notice = None;
                            c.last_error = Some(clean(&e.to_string()));
                        }
                        Ok(out) => {
                            c.last_checked = Some(checked.clone());
                            c.snapshot_requested = true;
                            if let Some(err) = out.snapshot.live_error.clone() {
                                c.last_error = Some(clean(&err));
                                c.last_notice = out.notice.map(|n| clean(&n));
                            } else if let Some(msg) = out.notice {
                                c.last_error = None;
                                c.last_notice = Some(clean(&msg));
                            } else if user_initiated {
                                c.last_error = None;
                                let summary = if out.snapshot.live_fetched {
                                    format!(
                                        "Synced {} Spot balances at {checked}.",
                                        out.snapshot.balances.len()
                                    )
                                } else {
                                    format!(
                                        "Checked Coinbase CLI ({}) at {checked}.",
                                        out.snapshot.auth_state.short_label()
                                    )
                                };
                                c.last_notice = Some(summary);
                            }
                            c.snapshot = Some(out.snapshot);
                        }
                    }
                });
            });
        })
        .detach();
    }

    fn cb_btn(
        &self,
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        kind: Btn,
        disabled: bool,
        job: CoinbaseJob,
        cx: &Context<Self>,
    ) -> gpui_kit::component::button::Button {
        Btn::of(
            id,
            label,
            kind,
            disabled,
            cx.listener(move |w, _, _, cx| w.coinbase_job(job.clone(), true, cx)),
        )
    }

    pub(super) fn panel_coinbase_view(
        &self,
        panel: RailPanel<'_>,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let (st, sess, policy) = (panel.state, panel.session, panel.policy);
        let c = &st.coinbase;
        let mode = self.break_ui_mode(cx);
        let preview = mode != BreakUiMode::Normal;
        let locked = sess.private_locked();
        let busy = c.action_seq.is_some() || locked || preview;
        let refreshing = c.status_seq.is_some();

        if !locked && !preview && !c.snapshot_requested && !refreshing {
            defer_pf(cx, |this, cx| {
                let need = with_window_state(cx, &this.window_id, |s| {
                    s.active_rail == PrivateFundsRailId::Coinbase
                        && !s.coinbase.snapshot_requested
                        && s.coinbase.status_seq.is_none()
                });
                if need {
                    this.coinbase_job(CoinbaseJob::Refresh { fetch_live: false }, false, cx);
                }
            });
        }

        let snap = c.snapshot.as_ref();
        let env_name = snap
            .map(|s| s.env_name.as_str())
            .unwrap_or(COINBASE_DEFAULT_ENV);
        let login_cmd = snap
            .map(|s| s.login_command.clone())
            .unwrap_or_else(|| device_login_command(env_name));
        let cli_installed = snap.is_some_and(|s| s.cli_installed);
        let authed = snap.is_some_and(|s| s.auth_state.is_authenticated());
        let checked_suffix = c
            .last_checked
            .as_deref()
            .map(|t| format!(" · Last checked {t}"))
            .unwrap_or_default();

        let (hdr_badge, hdr_tone, hdr_sub) = if let Some(s) = snap {
            let (lbl, tone) = auth_badge(&s.auth_state);
            let detail = match &s.auth_state {
                CoinbaseAuthState::DeviceLoginActive {
                    account,
                    expires_at,
                    ..
                } => {
                    let mut parts = vec![format!("Signed in via Device Login on `{}`", s.env_name)];
                    if let Some(a) = account.as_deref() {
                        parts.push(clean(a));
                    }
                    if let Some(exp) = expires_at.as_deref() {
                        parts.push(format!("expires {}", clean(exp)));
                    }
                    parts.join(" · ")
                }
                CoinbaseAuthState::CdpKeyActive { key_id_masked } => {
                    format!(
                        "Using CDP API key ({}) on `{}`.",
                        clean(key_id_masked),
                        s.env_name
                    )
                }
                CoinbaseAuthState::NotSignedIn => format!(
                    "CLI ready ({}) — run `{}` in Terminal to sign in.",
                    s.cli_version.as_deref().unwrap_or("installed"),
                    s.login_command
                ),
                CoinbaseAuthState::DeviceLoginInterrupted { state, recovery } => {
                    let rec = recovery
                        .as_deref()
                        .map(clean)
                        .unwrap_or_else(|| format!("Run `{}` in Terminal.", s.login_command));
                    format!("Session {state}: {rec}")
                }
                CoinbaseAuthState::NotInstalled => {
                    "Install `@coinbase/coinbase-cli` below to enable Device Login.".into()
                }
                CoinbaseAuthState::Error { message } => clean(message),
            };
            (lbl, tone, format!("{detail}{checked_suffix}"))
        } else if refreshing {
            (
                "Checking",
                NoticeTone::InfoBlue,
                "Checking local Coinbase CLI installation and Device Login state…".into(),
            )
        } else {
            (
                "Not checked",
                NoticeTone::Neutral,
                "Check Coinbase CLI installation and Device Login status.".into(),
            )
        };

        let check_btn = self.cb_btn(
            "cb-check-status",
            Format::pick(refreshing, "Checking…", "Check Status"),
            Btn::Ghost,
            busy || refreshing,
            CoinbaseJob::Refresh { fetch_live: false },
            cx,
        );
        let sync_btn = self.cb_btn(
            "cb-sync-live",
            Format::pick(refreshing, "Syncing…", "Sync Balances"),
            Btn::Primary,
            busy || refreshing || !authed || !policy.network_allowed,
            CoinbaseJob::Refresh { fetch_live: true },
            cx,
        );

        let mut pg = FormPageBuilder::new("coinbase-panel").gap(12.);
        if let Some(err) = &c.last_error {
            pg = pg.banner(
                NoticeTone::ErrorRed,
                "Coinbase CLI",
                Some(err.clone().into()),
                cx,
            );
        } else if let Some(note) = &c.last_notice {
            pg = pg.banner(
                NoticeTone::InfoBlue,
                "Coinbase CLI",
                Some(note.clone().into()),
                cx,
            );
        }

        pg = pg.bare_section("coinbase-status-group", cx).sub(
            "Coinbase for Agents · Device Login",
            hdr_sub,
            UiSurface::row_wrap()
                .child(StatusPill::label(hdr_badge, hdr_tone, cx))
                .child(check_btn)
                .child(sync_btn),
            cx,
        );

        // Checklist: Step 1 (Install CLI) -> Step 2 (Terminal Device Login & Env) -> Step 3 (Session)
        let copy_install = Btn::of(
            "cb-copy-install",
            "Copy Install",
            Btn::Ghost,
            locked,
            cx.listener(|w, _, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(COINBASE_INSTALL_CMD.into()));
                w.pf_update(cx, |s| {
                    s.coinbase.last_error = None;
                    s.coinbase.last_notice =
                        Some("Copied `npm install -g @coinbase/coinbase-cli` to clipboard.".into());
                });
            }),
        );
        let cmd_for_copy = login_cmd.clone();
        let copy_login = Btn::of(
            "cb-copy-login",
            "Copy Login Command",
            if cli_installed && !authed {
                Btn::Primary
            } else {
                Btn::Ghost
            },
            locked,
            cx.listener(move |w, _, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(cmd_for_copy.clone()));
                w.pf_update(cx, |s| {
                    s.coinbase.last_error = None;
                    s.coinbase.last_notice = Some(format!(
                        "Copied `{}` — paste it in your Terminal to complete Device Login.",
                        cmd_for_copy
                    ));
                });
            }),
        );
        let env_live_btn = self.cb_btn(
            "cb-env-live",
            "live",
            if env_name == "live" {
                Btn::Primary
            } else {
                Btn::Ghost
            },
            busy || env_name == "live",
            CoinbaseJob::SetEnv("live".into()),
            cx,
        );
        let env_cloak_btn = self.cb_btn(
            "cb-env-live-cloak",
            "live-cloak",
            if env_name == "live-cloak" {
                Btn::Primary
            } else {
                Btn::Ghost
            },
            busy || env_name == "live-cloak",
            CoinbaseJob::SetEnv("live-cloak".into()),
            cx,
        );
        let conns_btn = external_url_btn(
            self.service.clone(),
            self.window_id.clone(),
            (
                "cb-open-connections",
                "Coinbase Connections ↗",
                Btn::Ghost,
                "cb-open-connections",
            ),
            COINBASE_CONNECTIONS_URL.to_owned(),
            false,
        );
        let docs_btn = external_url_btn(
            self.service.clone(),
            self.window_id.clone(),
            ("cb-open-docs", "CDP Docs ↗", Btn::Ghost, "cb-open-docs"),
            COINBASE_DOCS_URL.to_owned(),
            false,
        );

        let cb_steps = [
            ("1. Install CLI", if cli_installed { 2u8 } else { 1 }),
            (
                "2. Device Login",
                if authed {
                    2
                } else if cli_installed {
                    1
                } else {
                    0
                },
            ),
            ("3. Session Ready", if authed { 2 } else { 0 }),
        ];
        let mut setup_rows = vec![
            UiSurface::padded(UiSurface::step_progress("cb-setup-steps", &cb_steps, cx))
                .into_any_element(),
            Row::kv_sub(
                "Custodial Account Disclosure",
                "Coinbase is a custodial KYC exchange account reached over direct HTTPS in \
                 Normal Web — separate from shielded self-custody rails. Cloak never reads or \
                 stores Coinbase OAuth tokens or CDP API keys.",
                "Custodial · HTTPS",
                cx,
            ),
            Row::selectable(
                "cb-step-install",
                format!(
                    "Step 1 · Install Coinbase CLI ({})",
                    if cli_installed {
                        snap.and_then(|s| s.cli_version.as_deref())
                            .unwrap_or("installed")
                    } else {
                        "not found"
                    }
                ),
                COINBASE_INSTALL_CMD,
                true,
                copy_install,
                cx,
            ),
            Row::sub(
                "CLI Environment",
                "Use `live` by default, or `live-cloak` if `live` already holds a CDP API key.",
                UiSurface::row_wrap()
                    .child(env_live_btn)
                    .child(env_cloak_btn),
                cx,
            ),
            Row::selectable(
                "cb-step-login",
                "Step 2 · Sign In via Device Login (Interactive Terminal)",
                login_cmd,
                true,
                copy_login,
                cx,
            ),
        ];

        let mut session_controls = UiSurface::row_wrap().child(conns_btn).child(docs_btn);
        if authed {
            session_controls = session_controls
                .child(self.cb_btn(
                    "cb-logout",
                    "Sign Out",
                    Btn::Danger,
                    busy || !policy.network_allowed,
                    CoinbaseJob::Logout {
                        forget_local: false,
                    },
                    cx,
                ))
                .child(self.cb_btn(
                    "cb-forget-local",
                    "Forget Local",
                    Btn::Ghost,
                    busy,
                    CoinbaseJob::Logout { forget_local: true },
                    cx,
                ));
        }
        setup_rows.push(Row::sub(
            "Step 3 · Verify & Manage Session",
            "After approving Device Login in your browser, click Sync Balances above. \
             Sign Out revokes the grant remotely; Forget Local clears local Keychain state.",
            session_controls,
            cx,
        ));
        pg = pg.bare_section("coinbase-setup-group", cx).rows(setup_rows);

        // Agent guardrails (`agent-controls`) & local MCP tools disclosure
        let mut ctrl_rows = vec![Row::kv_sub(
            "Local Agent MCP Tools (Read + Owner-Approved Proposals)",
            "Connected coding agents can inspect status, balances, and order previews \
             (`cloak_coinbase_status`, `cloak_coinbase_balances`, `cloak_coinbase_preview_order`) \
             or stage trades / x402 payments (`cloak_coinbase_propose_action`) for your approval.",
            "Local-only MCP",
            cx,
        )];
        if let Some(ctrl) = snap.and_then(|s| s.agent_controls.as_ref()) {
            let not_paused = matches!(
                ctrl.pause_status.to_ascii_lowercase().as_str(),
                "no" | "none" | "active" | "unpaused" | "false"
            );
            let (pause_lbl, pause_tone) = if not_paused {
                ("Active".to_owned(), NoticeTone::LiveGreen)
            } else {
                (
                    format!("Paused ({})", clean(&ctrl.pause_status)),
                    NoticeTone::SecurityOrange,
                )
            };
            ctrl_rows.push(Row::sub(
                "Coinbase Agent Controls",
                ctrl.pause_message.as_deref().map(clean).unwrap_or_else(|| {
                    "Server-side Coinbase spend limits enforced on this session.".into()
                }),
                StatusPill::label(pause_lbl, pause_tone, cx),
                cx,
            ));
            for lim in &ctrl.limits {
                let used = lim.used_value.as_deref().unwrap_or("0");
                let rem = lim.remaining_value.as_deref().unwrap_or("—");
                let val = mask_if_shielded(
                    &format!("{used} / {} {} (left {rem})", lim.max_value, lim.currency),
                    st.privacy_shield_hidden,
                );
                ctrl_rows.push(Row::kv_sub(
                    format!("{} · {}", clean(&lim.flow), clean(&lim.window_kind)),
                    format!("Owner: {}", clean(&lim.owner_kind)),
                    val,
                    cx,
                ));
            }
        }
        pg = pg
            .bare_section("coinbase-controls-group", cx)
            .rows(ctrl_rows);

        // Pending & recent agent proposals
        if let Some(s) = snap
            && !s.proposals.is_empty()
        {
            let now = Utc::now();
            let mut prop_rows = Vec::new();
            for prop in s.proposals.iter().rev().take(12) {
                let (badge_lbl, badge_tone) = proposal_badge(prop.status);
                let mut detail_parts = vec![clean(&prop.action.summary())];
                if let Some(prev) = prop.preview_summary.as_deref() {
                    detail_parts.push(clean(prev));
                }
                detail_parts.push(format!("Reason: {}", clean(&prop.rationale)));
                detail_parts.push(format!("By: {}", clean(&prop.proposed_by)));
                if let Some(note) = prop.resolution_note.as_deref() {
                    detail_parts.push(clean(note));
                }

                let mut trail =
                    UiSurface::row_wrap().child(StatusPill::label(badge_lbl, badge_tone, cx));
                if prop.status == CoinbaseProposalStatus::PendingOwnerApproval {
                    let expired = prop.expires_at <= now;
                    let drifted = s.policy_epoch > 0
                        && prop.policy_epoch > 0
                        && prop.policy_epoch != s.policy_epoch;
                    let can_exec =
                        !busy && policy.network_allowed && authed && !expired && !drifted;
                    trail = trail
                        .child(self.cb_btn(
                            format!("cb-approve-{}", prop.proposal_id),
                            "Approve & Execute",
                            Btn::Primary,
                            !can_exec,
                            CoinbaseJob::ExecuteProposal {
                                proposal_id: prop.proposal_id.clone(),
                                expected_sha256: prop.payload_sha256.clone(),
                            },
                            cx,
                        ))
                        .child(self.cb_btn(
                            format!("cb-decline-{}", prop.proposal_id),
                            "Decline",
                            Btn::Ghost,
                            busy,
                            CoinbaseJob::DismissProposal(prop.proposal_id.clone()),
                            cx,
                        ));
                }
                prop_rows.push(Row::sub(
                    clean(&prop.action.title()),
                    detail_parts.join(" · "),
                    trail,
                    cx,
                ));
            }
            pg = pg
                .bare_section("coinbase-proposals-group", cx)
                .rows(prop_rows);
        }

        pg.finish(cx)
    }
}
