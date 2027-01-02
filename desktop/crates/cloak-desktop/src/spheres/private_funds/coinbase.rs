//! Coinbase in Money. Show the next setup action for the selected profile.
//! Keep account details separate from balances, limits and pending approvals.

use std::rc::Rc;

use chrono::Utc;
use cloak_core::coinbase_cli::{
    COINBASE_CONNECTIONS_URL, COINBASE_DOCS_URL, COINBASE_INSTALL_CMD, CoinbaseAuthState,
    CoinbaseProposalStatus as Status, CoinbaseWorkspaceSnapshot,
};
use cloak_desktop_service::domains::coinbase::CoinbaseJob;
use cloak_desktop_service::domains::wallet_review::private_funds_policy::PrivateFundsRailId;
use cloak_ui_kit::{
    BreakUiMode, Btn, FormPageBuilder, Format, LucideIcon, NoticeTone, Row, StatusPill, UiSurface,
};
use gpui_kit::component::Disableable as _;
use gpui_kit::*;

use crate::workspace::WorkspaceWindow;

use super::models::{PrivateListRow, mask_if_shielded, sanitize_untrusted as clean};
use super::rail_panels::RailPanel;
use super::shell::defer_pf;
use super::state::{PrivateFundsUiState as State, with_window_state};

#[derive(Clone, Default)]
pub(super) struct CoinbasePanelState {
    snapshot: Option<(Rc<CoinbaseWorkspaceSnapshot>, ListState)>,
    pub snapshot_requested: bool,
    pub status_seq: Option<u64>,
    pub action_seq: Option<u64>,
    syncing: bool,
    details_open: bool,
    pub last_notice: Option<String>,
    pub last_error: Option<String>,
}

impl CoinbasePanelState {
    pub(super) fn live_fetched(&self) -> bool {
        self.snapshot.as_ref().is_some_and(|(s, _)| s.live_fetched)
    }

    pub(super) fn cancel_in_flight(&mut self) {
        (self.status_seq, self.action_seq) = (None, None);
    }

    pub(super) fn teardown(&mut self, hard: bool) {
        self.cancel_in_flight();
        self.details_open = false;
        if hard {
            *self = Self::default();
        } else {
            self.snapshot_requested = false;
            if let Some((account, _)) = &mut self.snapshot {
                let s = Rc::make_mut(account);
                s.balances.clear();
                s.agent_controls = None;
                s.live_fetched = false;
            }
        }
    }
}

pub(super) fn coinbase_balance_rows(st: &State, hidden: bool) -> Vec<PrivateListRow> {
    let Some((snap, _)) = &st.coinbase.snapshot else {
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

fn proposal_badge(st: Status) -> (&'static str, NoticeTone) {
    match st {
        Status::PendingOwnerApproval => ("Needs approval", NoticeTone::SecurityOrange),
        Status::Executing => ("Executing", NoticeTone::InfoBlue),
        Status::Executed => ("Executed", NoticeTone::LiveGreen),
        Status::OutcomeUnknown => ("Outcome unknown", NoticeTone::ErrorRed),
        Status::Failed => ("Rejected", NoticeTone::ErrorRed),
        Status::Denied => ("Declined", NoticeTone::Neutral),
    }
}

impl WorkspaceWindow {
    fn coinbase_job(&self, job: CoinbaseJob, cx: &mut Context<Self>) {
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
            c.syncing = matches!(job, CoinbaseJob::Refresh { fetch_live: true });
            c.last_notice = None;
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
                            c.snapshot_requested = true;
                            c.last_error = out.snapshot.live_error.as_deref().map(clean);
                            c.last_notice = out.notice.as_deref().map(clean);
                            let scroll = ListState::new(0, ListAlignment::Top, px(80.));
                            c.snapshot = Some((Rc::new(out.snapshot), scroll));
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
        let run = cx.listener(move |w, _: &ClickEvent, _, cx| w.coinbase_job(job.clone(), cx));
        Btn::of(id, label, kind, disabled, run)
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
        let refreshing = c.status_seq.is_some();
        let busy = c.action_seq.is_some() || refreshing || locked || preview;

        if !locked && !preview && !c.snapshot_requested && !refreshing {
            defer_pf(cx, |this, cx| {
                let need = with_window_state(cx, &this.window_id, |s| {
                    s.active_rail == PrivateFundsRailId::Coinbase
                        && !s.coinbase.snapshot_requested
                        && s.coinbase.status_seq.is_none()
                });
                if need {
                    this.coinbase_job(CoinbaseJob::Refresh { fetch_live: false }, cx);
                }
            });
        }

        let mut pg = FormPageBuilder::new("coinbase-panel").gap(12.);
        if let Some(err) = &c.last_error {
            pg = pg.banner(
                NoticeTone::ErrorRed,
                "Coinbase",
                Some(err.clone().into()),
                cx,
            );
        } else if let Some(note) = &c.last_notice {
            pg = pg.standalone(UiSurface::quiet(note.clone(), cx), cx);
        }

        let check = |cx: &Context<Self>| {
            self.cb_btn(
                "cb-check-status",
                Format::pick(refreshing, "Checking…", "Check again"),
                Btn::Ghost,
                busy,
                CoinbaseJob::Refresh { fetch_live: false },
                cx,
            )
        };
        let Some((account, scroll)) = &c.snapshot else {
            let status = if locked {
                "Locked"
            } else if preview {
                "Coinbase preview"
            } else if c.last_error.is_some() {
                "Couldn’t check Coinbase"
            } else {
                "Checking Coinbase…"
            };
            return pg
                .bare_section("coinbase-status-group", cx)
                .row(Row::custom(status, None, check(cx), cx))
                .finish(cx);
        };

        let authed = account.auth_state.is_authenticated();
        let check_failed = matches!(account.auth_state, CoinbaseAuthState::Error { .. });
        let mut profiles = UiSurface::row_wrap();
        for name in &account.profiles {
            let id = format!("cb-env-{name}");
            let target = name.clone();
            let select = cx.listener(move |w: &mut Self, _: &ClickEvent, _, cx| {
                w.coinbase_job(CoinbaseJob::SetEnv(target.clone()), cx)
            });
            let button = if name == &account.env_name {
                Btn::icon_choice(id, LucideIcon::Check, name.clone(), true, select)
            } else {
                Btn::choice(id, name.clone(), false, select)
            };
            profiles = profiles.child(button.disabled(busy));
        }
        let status = match &account.auth_state {
            CoinbaseAuthState::CdpKeyActive { .. } => "API key configured",
            CoinbaseAuthState::DeviceLoginActive { .. } => "Signed in",
            CoinbaseAuthState::NotInstalled => "Cloak can’t find the Coinbase CLI.",
            CoinbaseAuthState::NotSignedIn => "Signed out",
            CoinbaseAuthState::DeviceLoginInterrupted { .. } => "Sign-in interrupted",
            CoinbaseAuthState::Error { .. } => "Couldn’t check this profile",
        };
        pg = pg
            .bare_section("coinbase-status-group", cx)
            .row(Row::custom(
                "Profile",
                (!authed).then(|| status.into()),
                profiles,
                cx,
            ));

        if authed {
            let sync = self.cb_btn(
                "cb-sync-live",
                Format::pick(refreshing && c.syncing, "Syncing…", "Sync balances"),
                Btn::Primary,
                busy || !policy.network_allowed,
                CoinbaseJob::Refresh { fetch_live: true },
                cx,
            );
            let detail = account
                .live_fetched
                .then(|| format!("Updated {}", account.checked_at.format("%H:%M UTC")).into());
            pg = pg.row(Row::custom(status, detail, sync, cx));
        } else if check_failed {
            pg = pg.row(Row::custom(
                "Check the CLI in Terminal",
                None,
                check(cx),
                cx,
            ));
        } else if policy.network_allowed {
            let install = matches!(account.auth_state, CoinbaseAuthState::NotInstalled);
            let (id, label, command) = if install {
                (
                    "cb-copy-install",
                    "Install in Terminal if needed",
                    COINBASE_INSTALL_CMD,
                )
            } else {
                (
                    "cb-copy-login",
                    "Sign in from Terminal",
                    account.login_command.as_str(),
                )
            };
            let value = command.to_owned();
            let copy = Btn::of(
                id,
                "Copy command",
                Btn::Primary,
                busy,
                cx.listener(move |w, _, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(value.clone()));
                    w.pf_update(cx, |s| {
                        s.coinbase.last_error = None;
                        s.coinbase.last_notice =
                            Some("Copied. Run in Terminal, then check again.".into());
                    });
                }),
            );
            pg = pg.selectable(
                "cb-setup-command",
                label,
                command,
                true,
                Btn::pair(check(cx), copy),
                cx,
            );
        }

        let open = c.details_open;
        let details = Btn::v_ghost(
            "cb-details",
            Format::pick(open, "Hide details", "Connection details"),
            |this: &mut Self, cx| this.pf_update(cx, |s| s.coinbase.details_open ^= true),
            cx,
        )
        .aria_expanded(open);
        pg = pg.row(UiSurface::padded(
            UiSurface::bar()
                .justify_between()
                .child(UiSurface::quiet(
                    "Coinbase holds your funds. You approve trades and payments.",
                    cx,
                ))
                .child(details),
        ));
        if open {
            let version = account
                .cli_version
                .as_deref()
                .map(|v| format!("Coinbase CLI · {}", clean(v)))
                .unwrap_or_else(|| "Coinbase CLI".into());
            let detail = match &account.auth_state {
                CoinbaseAuthState::DeviceLoginActive {
                    account,
                    expires_at,
                    ..
                } => {
                    let mut parts = vec!["Device login".to_owned()];
                    if let Some(name) = account {
                        parts.push(mask_if_shielded(&clean(name), st.privacy_shield_hidden));
                    }
                    if let Some(exp) = expires_at {
                        parts.push(format!("Expires {}", clean(exp)));
                    }
                    parts.join(" · ")
                }
                CoinbaseAuthState::DeviceLoginInterrupted { state, recovery } => recovery
                    .as_deref()
                    .map(clean)
                    .unwrap_or_else(|| clean(state)),
                CoinbaseAuthState::Error { message } => clean(message),
                _ => format!("Checked {}", account.checked_at.format("%H:%M:%S UTC")),
            };
            let mut help = UiSurface::row_wrap();
            if authed || (!policy.network_allowed && !check_failed) {
                help = help.child(check(cx));
            }
            for (id, label, url) in [
                (
                    "cb-open-connections",
                    "Coinbase connections",
                    COINBASE_CONNECTIONS_URL,
                ),
                ("cb-open-docs", "Developer docs", COINBASE_DOCS_URL),
            ] {
                help = help.child(Self::external_link(id, label, url, false, cx));
            }
            pg = pg
                .sub(version, detail, help, cx)
                .row(
                    Row::new("Account access")
                        .subtitle("Coinbase verifies your identity. Cloak uses direct HTTPS. Credentials stay with the CLI.")
                        .render(cx),
                )
                .row(
                    Row::new("Local agents")
                        .subtitle("Agents can check balances, preview orders and request trades or payments.")
                        .render(cx),
                );
            if matches!(
                account.auth_state,
                CoinbaseAuthState::DeviceLoginActive { .. }
            ) {
                let sign_out = self.cb_btn(
                    "cb-logout",
                    "Sign out",
                    Btn::Danger,
                    busy || !policy.network_allowed,
                    CoinbaseJob::Logout {
                        forget_local: false,
                    },
                    cx,
                );
                let forget = self.cb_btn(
                    "cb-forget-local",
                    "Forget local",
                    Btn::Ghost,
                    busy,
                    CoinbaseJob::Logout { forget_local: true },
                    cx,
                );
                pg = pg.sub(
                    "Device login",
                    "Sign out revokes access at Coinbase. Forget local clears this device only.",
                    Btn::pair(sign_out, forget),
                    cx,
                );
            }
        }

        // Spend limits and pending approvals stay visible even when details are closed.
        if let Some(ctrl) = account.agent_controls.as_ref() {
            let mut ctrl_rows = Vec::new();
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
            ctrl_rows.push(
                Row::new("Agent controls")
                    .maybe_subtitle(ctrl.pause_message.as_deref().map(|msg| clean(msg).into()))
                    .status(pause_lbl, pause_tone, cx)
                    .render(cx)
                    .into_any_element(),
            );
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
            pg = pg
                .bare_section("coinbase-controls-group", cx)
                .rows(ctrl_rows);
        }

        let count = account.proposals.len();
        if count > 0 {
            let account = Rc::clone(account);
            let can_approve = !busy && policy.network_allowed && authed;
            let render = move |this: &Self, index: usize, cx: &Context<Self>| {
                let prop = &account.proposals[index];
                let epoch = account.policy_epoch;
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
                if prop.status == Status::PendingOwnerApproval {
                    let expired = prop.expires_at <= Utc::now();
                    let drifted = epoch > 0 && prop.policy_epoch > 0 && prop.policy_epoch != epoch;
                    let can_exec = can_approve && !expired && !drifted;
                    trail = trail
                        .child(this.cb_btn(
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
                        .child(this.cb_btn(
                            format!("cb-decline-{}", prop.proposal_id),
                            "Decline",
                            Btn::Ghost,
                            busy,
                            CoinbaseJob::DismissProposal(prop.proposal_id.clone()),
                            cx,
                        ));
                }
                let title = clean(&prop.review_title());
                Row::sub(title, detail_parts.join(" · "), trail, cx)
            };

            let group = "coinbase-proposals-group";
            let requests = if count <= 5 {
                // Let short queues wrap naturally at any text size.
                UiSurface::group_rows(group, (0..count).map(|i| render(self, i, cx)), cx)
            } else {
                let row = cx.processor(move |this, i, _, cx| render(this, i, cx));
                let panel = UiSurface::group_box(group, cx).h(rems(20.));
                Self::quill_list(panel, scroll.clone(), count, px(80.), row)
            };
            pg = pg.standalone(requests, cx);
        }
        pg.finish(cx)
    }
}
