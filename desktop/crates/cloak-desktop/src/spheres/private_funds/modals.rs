//! Shared cross-rail overlays rendered ONCE inside `PrivateRailShell`:
//! ERC-7730 Clear-Sign, USB HID Hardware Signer, Allowance Manager (4-state), Privacy Audit.

use std::path::PathBuf;

#[cfg(any(test, feature = "fixture-pilot"))]
use super::state::FixtureSweep;
use cloak_core::security_profile::SecurityProfile;
use cloak_desktop_service::domains::wallet_review::custody_bridge::{
    CustomAllowanceTarget, DEFAULT_USDC_SPENDERS, LiveAllowanceEntry, LiveClearSignDispatchOutcome,
    ZeroizingText,
};
use cloak_desktop_service::domains::wallet_review::private_funds_policy::{
    AllowanceBadgeState, HARDWARE_SIGNER_BOUNDARY_NOTICE, PrivateClearSignPlan,
    PrivateFundsPostureDecision, PrivateFundsRailId, evaluate_safe_zodiac_policy,
};
use cloak_desktop_service::{
    ActivityOutcome, DesktopService, PresenceEvidence, ServiceError, ServiceSnapshot,
};
#[cfg(any(test, feature = "fixture-pilot"))]
use cloak_ui_kit::act_btn;
use cloak_ui_kit::{
    BreakUiMode, Btn, NoticeTone, action_group, banner, btn, btn_pair, col, end_truncate,
    grouped_rows, header_bar, human_plural, kv_sub, labeled_checkbox, list_or_notice,
    middle_truncate, modal_frame, pick, quiet_value, section_kv, selectable_row, status_pill,
    virtual_list_frame, vlist_row, wrap_bar,
};
use gpui_kit::component::{ActiveTheme as _, Sizable as _, h_flex, input::Input, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use wallet_clear_sign_core::parse_eip55_or_hex_address;

use crate::workspace::WorkspaceWindow;

use super::RailClearSignSpec;
use super::models::{activity_outcome_badge, allowances_for_mode, hardware_devices_for_mode};
use super::rail_panels::ppv2_chain_meta;
use super::shell::{choice_bar, input_strip, pf_row};
use super::state::{
    ActivePrivateModal, AllowanceItem, MoneriumEnvChoice, PrivateFundsUiState, StagedConfirmEffect,
    WalletRead, copy_owned_secret_to_clipboard, ensure_window_inputs, parse_nonzero_evm_addr,
    scrub_owned_clipboard_if_matching, wipe_opt_secret, wipe_secret_string, with_window_state,
};

// A late completion may release its own busy state, never a newer request's.
fn finish_request(current: &mut Option<u64>, seq: u64) -> bool {
    current.take_if(|id| *id == seq).is_some()
}

async fn receive_presence(
    rx: smol::channel::Receiver<Result<PresenceEvidence, ServiceError>>,
) -> Result<PresenceEvidence, String> {
    match rx.recv().await {
        Ok(result) => result.map_err(|err| err.to_string()),
        Err(_) => Err("Owner authentication did not complete.".into()),
    }
}

fn session_restricted(snapshot: &ServiceSnapshot) -> bool {
    snapshot.locked
        || snapshot.offline_session_enforced
        || snapshot.security_profile == SecurityProfile::LocalOnly
}

fn session_current(now: &ServiceSnapshot, generation: u64, epoch: u64, require_tor: bool) -> bool {
    !session_restricted(now)
        && (!require_tor || now.tor_available)
        && now.service_generation == generation
        && now.policy_epoch == epoch
}

fn all_acknowledged(st: &PrivateFundsUiState, plan: &PrivateClearSignPlan) -> bool {
    plan.required_acks
        .iter()
        .all(|(id, _)| st.clear_sign_acks.contains(id))
}

fn apply_allowance_scan(s: &mut PrivateFundsUiState, entries: Vec<LiveAllowanceEntry>) {
    use AllowanceBadgeState::{RevokePending, RevokedVerified};
    let count = entries.len();
    s.allowance_chain_ids.clear();
    s.allowances.clear();
    for mut e in entries {
        s.allowance_chain_ids.insert(e.id.clone(), e.chain_id);
        if e.state != RevokedVerified
            && let Some((_, prior)) = s.pending_revokes.get_mut(&e.id)
        {
            *prior = e.state;
            e.state = RevokePending;
        }
        s.allowances.push(AllowanceItem {
            id: e.id,
            token_symbol: e.token_symbol,
            token_decimals: e.token_decimals,
            token_address: e.token_address,
            spender_label: e.spender_label,
            spender_address: e.spender_address,
            amount_display: e.amount_display,
            state: e.state,
        });
    }
    // The wallet omits zero allowances. A complete scan retires those pending revokes.
    s.pending_revokes.retain(|id, _| {
        s.allowances
            .iter()
            .any(|item| item.id == *id && item.state == RevokePending)
    });
    s.allowance_scan_status = Some(format!(
        "Checked {DEFAULT_USDC_SPENDERS} spenders for canonical USDC over Tor. Found {}.",
        human_plural(count, "active approval", "active approvals")
    ));
}

pub(super) fn clear_wallet_reviews(s: &mut PrivateFundsUiState) {
    s.clear_pool();
    s.clear_overview_data();
    s.dry_run_records.clear();
    s.clear_allowances();
    s.dismiss_clear_sign();
    s.clear_sign_mutated_banner = None;
    s.clear_sign_dry_run_confirmed = false;
    s.clear_sign_dispatch_gen = None;
    s.staged_effect = None;
    s.clear_sign_live_receipt = None;
}

struct ClearSignGuard {
    posture: PrivateFundsPostureDecision,
    posture_blocked: bool,
    stale: bool,
    zama_revoked: bool,
}

fn eval_clear_sign_guard(
    svc: &cloak_desktop_service::DesktopService,
    st: &PrivateFundsUiState,
    plan: &PrivateClearSignPlan,
    live_gen: u64,
    live_epoch: u64,
) -> ClearSignGuard {
    let posture =
        svc.evaluate_rail_posture(plan.rail, plan.is_mainnet, st.monerium_prod_opted_in, true);
    let zama_revoked = plan.rail == PrivateFundsRailId::Zama && st.zama_wrapper_revoked;
    let posture_blocked = zama_revoked
        || if plan.rail == PrivateFundsRailId::PqaiEthereum {
            posture.requires_hard_teardown
        } else {
            !posture.network_allowed || !posture.writes_allowed
        };
    let env_drifted = (plan.rail == PrivateFundsRailId::Monerium
        && ((st.monerium_env == MoneriumEnvChoice::Production) != plan.is_mainnet))
        || (plan.rail == PrivateFundsRailId::PrivacyPoolsV2
            && ppv2_chain_meta(st.ppv2_chain).0 != plan.chain_id);
    let stale = st.clear_sign_mutated_banner.is_some()
        || plan
            .prepared_pool
            .as_ref()
            .is_some_and(|q| q.expires_at_unix <= chrono::Utc::now().timestamp())
        || plan.revision != st.clear_sign_revision
        || plan.service_generation != live_gen
        || plan.policy_epoch != live_epoch
        || env_drifted;
    ClearSignGuard {
        posture,
        posture_blocked,
        stale,
        zama_revoked,
    }
}

fn finish_revoke(
    s: &mut PrivateFundsUiState,
    id: &str,
    seq: u64,
    receipt: Option<&LiveClearSignDispatchOutcome>,
    revision: u64,
) {
    use AllowanceBadgeState::{RevokePending, RevokedVerified};
    let Some(&(_, prior)) = s
        .pending_revokes
        .get(id)
        .filter(|(request, _)| *request == seq)
    else {
        return;
    };
    let Some(item) = s
        .allowances
        .iter_mut()
        .find(|a| a.id == id && a.state == RevokePending)
    else {
        return;
    };
    // Revoke errors before dispatch are safe to retry. Lost replies have a recorded unknown outcome.
    let status = match receipt.map(LiveClearSignDispatchOutcome::activity_outcome) {
        Some(ActivityOutcome::Confirmed) => {
            item.state = RevokedVerified;
            item.amount_display = format!("0 {}", item.token_symbol);
            // A scan begun before the receipt may still contain the old approval.
            s.allowance_scan_gen = None;
            "Revoke confirmed."
        }
        Some(ActivityOutcome::Submitted) => "Revoke submitted. Waiting for confirmation.",
        Some(ActivityOutcome::OutcomeUnknown) => {
            "Revoke outcome unknown. Check Activity before retrying."
        }
        _ => {
            item.state = prior;
            "Revoke did not complete. The approval is still active."
        }
    };
    if item.state != RevokePending {
        s.pending_revokes.remove(id);
    }
    s.allowance_scan_status = Some(format!("{} · {status}", item.spender_label));
    if s.clear_sign_plan
        .as_ref()
        .is_some_and(|p| p.revision == revision)
        && s.clear_sign_mutated_banner.is_none()
    {
        s.clear_sign_live_receipt = receipt.cloned();
    }
}

fn is_known_mainnet_chain(chain_id: u64) -> bool {
    matches!(
        chain_id,
        1 | 10 | 56 | 100 | 137 | 250 | 324 | 8453 | 42161 | 43114 | 59144
    )
}

fn is_live_custody_clear_sign_op(op: &str) -> bool {
    matches!(
        op,
        "evm.allowance.revoke"
            | "ppv2.deposit"
            | "ppv2.relayed_withdraw"
            | "safe.v141.execTransaction"
            | "defi.local.plan"
            | "evm.eoa.call"
    )
}

fn plan_outcome<'a>(
    service: &DesktopService,
    plan: &PrivateClearSignPlan,
    receipt: Option<&'a LiveClearSignDispatchOutcome>,
) -> (
    Option<ActivityOutcome>,
    Option<&'a LiveClearSignDispatchOutcome>,
) {
    let pid = cloak_desktop_service::clear_sign_proposal_id(plan.revision, &plan.plan_jcs_sha256);
    let receipt = receipt.filter(|r| r.proposal_id == pid);
    let outcome = receipt
        .map(LiveClearSignDispatchOutcome::activity_outcome)
        .or_else(|| {
            service
                .list_clear_sign_outcomes()
                .into_iter()
                .find(|r| r.proposal_id == pid)
                .map(|r| r.outcome)
        });
    (outcome, receipt)
}

fn blocks_resubmit(plan: &PrivateClearSignPlan, outcome: Option<ActivityOutcome>) -> bool {
    use ActivityOutcome::*;
    (plan.prepared_pool.is_some() && outcome.is_some())
        || matches!(
            outcome,
            Some(AwaitingSignature | Submitted | Confirmed | OutcomeUnknown)
        )
}

impl WorkspaceWindow {
    pub(super) fn render_active_private_modal(
        &self,
        st: &PrivateFundsUiState,
        tor_available: bool,
        offline_or_local: bool,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        use ActivePrivateModal as Modal;
        let (id, title, subtitle, body) = match st.active_modal {
            Modal::None => return None,
            Modal::ClearSign => {
                let (title, subtitle, body) =
                    self.render_clear_sign_modal(st, offline_or_local, cx);
                ("private-clear-sign-modal", title, subtitle, body)
            }
            Modal::HardwareSigner => (
                "private-hardware-modal",
                "USB HID Hardware Signer (Ledger & Trezor)",
                "Direct USB cable only; wireless bridges and EOL Nano S are blocked.",
                self.render_hardware_signer_modal(st, cx),
            ),
            Modal::AllowanceManager => (
                "private-allowance-modal",
                "Allowance Manager & Clear-Signed Revoke",
                "Check USDC approvals over Tor and review each revoke before signing.",
                self.render_allowance_manager_modal(st, tor_available, offline_or_local, cx),
            ),
            Modal::PrivacyAudit => (
                "private-audit-modal",
                "Vaults and privacy",
                "Wallet status and privacy settings. Sweep previews are read-only.",
                self.render_privacy_audit_modal(st, tor_available, offline_or_local, cx),
            ),
            Modal::SeedRecovery => (
                "private-seed-recovery-modal",
                "Seed Creation, Import & .cloakvault Recovery",
                "12-word EVM shielded seed, 24-word Zcash Orchard seed, and 0600 encrypted backups.",
                self.render_seed_recovery_modal(st, tor_available, offline_or_local, cx),
            ),
        };
        let frame = modal_frame(
            id,
            title,
            Some(subtitle.into()),
            format!("{id}-close"),
            cx.listener(|this, _, _, cx| {
                this.close_private_modal(cx);
            }),
            cx,
        );
        Some(frame.child(body).into_any_element())
    }

    pub(crate) fn close_private_modal(&mut self, cx: &mut Context<Self>) -> bool {
        let wid = self.window_id.clone();
        let (was_open, had_seed) = with_window_state(cx, &wid, |s| {
            let open = s.active_modal != ActivePrivateModal::None;
            if !open {
                return (false, false);
            }
            let revealed = s.seed_phrase_revealed.is_some()
                || s.zcash_seed_revealed.is_some()
                || s.owned_clipboard_digest.is_some();
            s.clear_recovery_secrets();
            s.clear_sign_dispatch_gen = None;
            if s.seed_busy_gen.take().is_some() {
                s.seed_status_note = None;
            }
            s.bump_generation();
            s.pending_input_sync = Some(s.active_rail);
            s.active_modal = ActivePrivateModal::None;
            (true, revealed)
        });
        if was_open {
            if had_seed {
                scrub_owned_clipboard_if_matching(cx, &wid, None, &self.service);
            }
            cx.notify();
        }
        was_open
    }

    fn render_clear_sign_modal(
        &self,
        st: &PrivateFundsUiState,
        offline_or_local: bool,
        cx: &mut Context<Self>,
    ) -> (&'static str, &'static str, Div) {
        let field = |id: &'static str, label: &'static str, text: &str| {
            selectable_row(id, label, text, true, div(), cx)
        };
        let review = |body| {
            (
                "ERC-7730 Clear-Sign Review",
                "Local calldata decoder, Safe v1.4.1 EIP-712 verifier, and ApprovalBindingV3 digest.",
                body,
            )
        };
        let Some(plan) = &st.clear_sign_plan else {
            return review(banner(
                NoticeTone::Neutral,
                "No ERC-7730 clear-sign plan staged",
                "Stage a transfer, revoke, Safe batch, HOPR connect, or Monerium order.",
                cx,
            ));
        };
        if plan.rail == PrivateFundsRailId::Overview {
            let quoted = st.wallet_views.quote.as_ref();
            let expiry = super::state::quote_expiry(plan, quoted)
                .map(|time| time.to_rfc3339())
                .unwrap_or_else(|| "Expired".into());
            let mut body = col()
                .child(kv_sub("Request", &plan.headline, &plan.amount_display, cx))
                .child(field(
                    "pf-quote-recipient",
                    "Destination",
                    &plan.target_display,
                ));
            if matches!(st.wallet_views.pending, Some((WalletRead::Quote, _))) {
                body = body.child(quiet_value("Getting a quote over Tor…", cx));
            }
            if let Some(q) = quoted {
                let amount = |value: &str| format!("{value} {}", q.destination_token_symbol);
                let fee = format!("Fee · {} {}", q.fee_decimal, q.source_token_symbol);
                let minimum = amount(&q.min_received_decimal);
                body = body.child(kv_sub("Minimum received", fee, minimum, cx));
                if let Some(value) = &q.expected_buy_amount_decimal {
                    let expected = amount(value);
                    body = body.child(kv_sub("Expected amount", "Before slippage", expected, cx));
                }
                if let Some(credits) = &q.estimated_ai_credits_usd {
                    let price = format!("${credits}");
                    body = body.child(kv_sub(
                        "Estimated credits",
                        "Provider pricing may vary.",
                        price,
                        cx,
                    ));
                }
                if let Some(address) = &q.fresh_ephemeral_address {
                    body = body.child(field(
                        "pf-quote-one-time",
                        "One-time address · Preview only",
                        address,
                    ));
                }
            }
            let body = body.child(kv_sub(
                "Expires",
                "Editing any field cancels this preview.",
                expiry,
                cx,
            ));
            #[cfg(any(test, feature = "fixture-pilot"))]
            let body = body.when(self.service.is_fixture_mode(), |body| {
                body.child(self.fixture_quote(st, plan, cx))
            });
            return ("Review request", "Preview only. No funds will move.", body);
        }
        let all_acks = all_acknowledged(st, plan);
        let g = eval_clear_sign_guard(
            &self.service,
            st,
            plan,
            st.last_service_generation,
            st.last_policy_epoch,
        );
        let pool = plan.prepared_pool.as_deref();
        let mut rows = vec![
            kv_sub(
                "Rail & Chain",
                format!("Rev {} · Policy epoch {}", plan.revision, plan.policy_epoch),
                format!("{} · Chain {}", plan.rail.spec().short_label, plan.chain_id),
                cx,
            ),
            kv_sub(
                "Exact Amount",
                "Exact integer / U256 units (zero float rounding)",
                plan.amount_display.clone(),
                cx,
            ),
            field(
                "pf-cs-target",
                match pool {
                    Some(q) if q.kind == "deposit" => "Deposit Processor",
                    Some(_) => "Relayer Processor",
                    None => "Target / Counterparty",
                },
                pool.map_or(plan.target_display.as_str(), |q| {
                    q.processor_address.as_str()
                }),
            ),
            field(
                "pf-cs-jcs-digest",
                "RFC 8785 JCS Digest",
                &plan.plan_jcs_sha256,
            ),
        ];
        if let Some(q) = pool {
            if let Some(recipient) = &q.recipient {
                rows.push(field("pf-pool-recipient", "Recipient", recipient));
            }
            let expires = chrono::DateTime::from_timestamp(q.expires_at_unix, 0)
                .map_or_else(|| q.expires_at_unix.to_string(), |time| time.to_rfc3339());
            rows.push(field(
                "pf-pool-fee",
                "Fee",
                &format!("{} {}", q.fee_decimal, q.fee_symbol),
            ));
            rows.push(field("pf-pool-expiry", "Expires", &expires));
            rows.push(field("pf-pool-op", "Wallet operation", &q.op_id));
            rows.push(field(
                "pf-pool-hash",
                "Wallet plan SHA-256",
                &middle_truncate(&q.plan_sha256, 24),
            ));
        } else if let Some(ref dec) = plan.decoded_call {
            rows.push(kv_sub(
                format!("ERC-7730 Decode · {}", dec.protocol),
                dec.summary.clone(),
                pick(dec.blind_calldata_warning, "Blind calldata", &dec.action),
                cx,
            ));
        }
        if let Some(ref sh) = plan.safe_hashes {
            let pol = evaluate_safe_zodiac_policy(
                &plan.target_display,
                plan.safe_operation.unwrap_or(0),
                plan.requested_micro_usd.unwrap_or(0),
                st.safe_zodiac_cap_micro_usd,
            );
            rows.push(selectable_row(
                "pf-cs-safe-tx-hash",
                "Safe v1.4.1 EIP-712 Hash",
                sh.safe_tx_hash_hex.clone(),
                true,
                quiet_value(pol.reason, cx),
                cx,
            ));
        }
        let sidecar_ready = st.wallet_sidecar_ready();
        let preview = self.service.is_fixture_mode() || self.is_any_break_ui_active(cx);
        let live_custody_path =
            !preview && sidecar_ready && is_live_custody_clear_sign_op(&plan.operation_kind);
        let dispatching = st.clear_sign_dispatch_gen.is_some();
        let needs_pool_review = !preview
            && plan.rail == PrivateFundsRailId::PrivacyPoolsV2
            && (!sidecar_ready || pool.is_none() || g.stale || st.ppv2_unknown_outcome_pending);
        rows.push(kv_sub(
            "Custody Sidecar",
            if preview {
                "Preview only. Nothing will be sent."
            } else if sidecar_ready {
                "Verified cloak-wallet sidecar staged (Tor-only broadcast)."
            } else {
                "Custody sidecar not staged — local Clear-Sign dry-run review only."
            },
            pick(sidecar_ready, "Staged · Verified", "Not staged"),
            cx,
        ));
        if !preview
            && !plan.operation_kind.starts_with("ppv2.")
            && let Some(hw) = st.selected_hardware_device()
        {
            rows.push(kv_sub(
                "USB Hardware Signer",
                format!("{} {} · FW {}", hw.vendor, hw.model, hw.firmware_version),
                hw.transport,
                cx,
            ));
        }
        let (effective_live_outcome, receipt) =
            plan_outcome(&self.service, plan, st.clear_sign_live_receipt.as_ref());
        let pending_revoke = matches!(&st.staged_effect,
            Some((_, StagedConfirmEffect::AllowanceRevoke { allowance_id }))
                if st.pending_revokes.contains_key(allowance_id));
        let blocked = dispatching
            || needs_pool_review
            || pending_revoke
            || offline_or_local
            || blocks_resubmit(plan, effective_live_outcome)
            || g.stale
            || g.posture_blocked
            || st.clear_sign_dry_run_confirmed;
        let confirm_lbl = if dispatching {
            "Authorizing & Broadcasting…"
        } else if needs_pool_review && effective_live_outcome.is_none() {
            "Refresh and prepare a new review"
        } else if pending_revoke {
            "Revoke pending"
        } else if let Some(outcome) = effective_live_outcome {
            match outcome {
                ActivityOutcome::RevertedWithFees | ActivityOutcome::Expired if pool.is_none() => {
                    pick(live_custody_path, "Retry Transaction", "Retry Dry-Run")
                }
                _ => outcome.label(),
            }
        } else if st.clear_sign_dry_run_confirmed {
            "Dry-Run Recorded"
        } else if live_custody_path {
            "Confirm with Owner Presence & Broadcast"
        } else {
            "Verify Plan & Record Dry-Run"
        };
        let confirm_btn = btn(
            "pf-cs-confirm-plan",
            confirm_lbl,
            Btn::Primary,
            blocked || !all_acks,
            cx.listener(|this, _, _, cx| this.confirm_staged_clear_sign(cx)),
        )
        .small();
        let actions = wrap_bar().justify_end();
        #[cfg(any(test, feature = "fixture-pilot"))]
        let actions = actions.when(self.service.is_fixture_mode(), |actions| {
            actions.justify_between().child(act_btn(
                "pf-cs-sim-mutation",
                "Simulate Revision Mutation",
                Btn::Ghost,
                cx.listener(|this, _, _, cx| {
                    this.pf_update(cx, |s| {
                        s.clear_sign_revision = s.clear_sign_revision.saturating_add(1);
                        let rev = s.clear_sign_revision;
                        s.invalidate_clear_sign(&format!(
                            "Mutated to rev {rev}; all checkboxes cleared."
                        ));
                    });
                }),
            ))
        });
        let outcome = effective_live_outcome.or(st
            .clear_sign_dry_run_confirmed
            .then_some(ActivityOutcome::PreviewDryRun));
        let warning = |title: SharedString, detail: SharedString| {
            banner(NoticeTone::SecurityOrange, title, detail, cx)
        };
        let body = col()
            .when_some(st.clear_sign_mutated_banner.clone(), |el, msg| {
                el.child(banner(
                    NoticeTone::ErrorRed,
                    "Plan mutated — acks cleared",
                    msg,
                    cx,
                ))
            })
            .when(g.posture_blocked && !g.stale, |el| {
                let notice = if g.zama_revoked {
                    warning(
                        "Zama wrapper revoked — action blocked".into(),
                        "Revoked wrapper contracts are blocked even with a staged plan.".into(),
                    )
                } else {
                    warning(g.posture.headline.into(), g.posture.detail.into())
                };
                el.child(notice)
            })
            .when(plan.is_mainnet, |el| {
                el.child(warning(
                    "Mainnet live funds guard".into(),
                    "Explicit opt-in required per tx; pressing Enter never confirms.".into(),
                ))
            })
            .child(grouped_rows("clear-sign-fields-group", rows, cx))
            .child(banner(
                NoticeTone::Neutral,
                "Privacy & Execution Boundary",
                format!(
                    "{} {}",
                    plan.disclosure_note, plan.honest_execution_boundary
                ),
                cx,
            ))
            .child(
                v_flex()
                    .gap_1p5()
                    .children(plan.required_acks.iter().map(|(id, lbl)| {
                        let aid = id.clone();
                        labeled_checkbox(
                            format!("pf-cs-ack-{id}"),
                            lbl.clone(),
                            st.clear_sign_acks.contains(id),
                            blocked,
                            cx.listener(move |this, checked, _, cx| {
                                this.pf_update(cx, |s| {
                                    if *checked {
                                        s.clear_sign_acks.insert(aid.clone());
                                    } else {
                                        s.clear_sign_acks.remove(&aid);
                                    }
                                });
                            }),
                        )
                    })),
            )
            .when_some(outcome, |el, outcome| {
                let (label, tone) = activity_outcome_badge(outcome);
                let (title, detail) = match receipt {
                    Some(r) if r.stage == "asp_screening_pending" => {
                        ("Deposit screening pending", r.summary.clone())
                    }
                    Some(r) if r.stage == "failed" => {
                        ("Rejected before broadcast", r.summary.clone())
                    }
                    Some(r) if r.stage == "awaiting_hardware_signature" => (
                        "Awaiting hardware signature · Not sent",
                        format!(
                            "{} ({} packets prepared)",
                            r.summary,
                            r.hardware_packets_hex.len()
                        ),
                    ),
                    Some(r) => (label, r.summary.clone()),
                    None if outcome == ActivityOutcome::PreviewDryRun => {
                        (label, "Reviewed locally. Nothing was sent.".into())
                    }
                    None => (
                        label,
                        "Check the recorded outcome in Activity before retrying.".into(),
                    ),
                };
                el.child(banner(tone, title, detail, cx))
            })
            .child(actions.child(confirm_btn));
        review(body)
    }

    #[cfg(any(test, feature = "fixture-pilot"))]
    fn fixture_quote(
        &self,
        st: &PrivateFundsUiState,
        plan: &PrivateClearSignPlan,
        cx: &mut Context<Self>,
    ) -> Div {
        use wallet_clear_sign_core::format_exact_decimal;
        let (src, dst) = (st.quote_source, st.quote_target);
        let id = plan.approval_binding.approval_id;
        let ai = plan.operation_kind == "preview.fund_ai";
        // At 2,000 simulated dollars per ETH, one micro-dollar buys 500,000,000 wei.
        let minimum = super::state::parse_positive_decimal_units(
            &st.amount_draft,
            src.relay_decimals() as u8,
        )
        .ok()
        .and_then(|units| match (src.is_stablecoin(), dst.is_stablecoin()) {
            (true, false) => units.checked_mul_u64(500_000_000),
            (false, true) => Some(units.div_rem_u64(500_000_000).0),
            _ => Some(units),
        })
        .and_then(|units| units.checked_mul_u64(10_000 - st.slippage_bps))
        .map(|units| units.div_rem_u64(10_000).0)
        .filter(|min| !min.is_zero());
        let Some(min) = minimum else {
            return col().child(quiet_value(
                "Choose an amount with a nonzero simulated return.",
                cx,
            ));
        };
        let output = format_exact_decimal(min, dst.relay_decimals() as u8, true);
        col()
            .child(kv_sub(
                "Simulated minimum",
                "Sample rate of $2,000 per ETH and no fees.",
                format!("{output} {}", dst.symbol()),
                cx,
            ))
            .when(ai, |body| {
                body.child(kv_sub(
                    "One-time test address",
                    "Cannot receive funds.",
                    format!("fixture:{id}"),
                    cx,
                ))
            })
            .child(act_btn(
                "pf-quote-simulate",
                "Simulate settlement",
                Btn::Ghost,
                cx.listener(move |this, _, _, cx| {
                    let Ok(now) = this.service.snapshot() else {
                        return;
                    };
                    this.pf_update(cx, |s| {
                        let Some(current) = &s.clear_sign_plan else {
                            return;
                        };
                        let g = eval_clear_sign_guard(
                            &this.service,
                            s,
                            current,
                            now.service_generation,
                            now.policy_epoch,
                        );
                        if current.approval_binding.approval_id != id
                            || super::state::quote_expiry(current, None).is_none()
                            || g.stale
                            || g.posture_blocked
                            || s.active_modal != ActivePrivateModal::ClearSign
                        {
                            return;
                        }
                        if ai {
                            s.fixture_vaults.insert(id, FixtureSweep::Ready);
                        }
                        s.discard_quote();
                        s.set_status(pick(
                            ai,
                            "Simulation complete. Open Audit to review the test vault.",
                            "Swap simulated. No funds moved.",
                        ));
                    });
                }),
            ))
    }

    fn confirm_staged_clear_sign(&mut self, cx: &mut Context<Self>) {
        let svc = self.service.clone();
        let snap = match svc.snapshot() {
            Ok(s) => s,
            Err(err) => {
                self.pf_update(cx, |s| {
                    s.set_error(format!("Cannot verify live session posture: {err}"));
                });
                return;
            }
        };
        let win_id = self.window_id.clone();
        let is_preview = self.is_any_break_ui_active(cx) || svc.is_fixture_mode();
        let live_prep = with_window_state(cx, &win_id, |s| {
            let p = s.clear_sign_plan.clone()?;
            let all_acks = all_acknowledged(s, &p);
            if p.rail == PrivateFundsRailId::Overview
                || s.clear_sign_dry_run_confirmed
                || s.clear_sign_dispatch_gen.is_some()
                || s.clear_sign_mutated_banner.is_some()
                || !all_acks
                || blocks_resubmit(
                    &p,
                    plan_outcome(&svc, &p, s.clear_sign_live_receipt.as_ref()).0,
                )
            {
                return None;
            }
            let g = eval_clear_sign_guard(&svc, s, &p, snap.service_generation, snap.policy_epoch);
            let drifted = session_restricted(&snap) || g.stale || g.posture_blocked;
            if drifted {
                s.clear_sign_acks.clear();
                s.clear_sign_dry_run_confirmed = false;
                s.staged_effect = None;
                s.clear_sign_mutated_banner = Some(if g.zama_revoked {
                    "Zama wrapper revoked before confirm; acknowledgments cleared.".into()
                } else if g.posture_blocked {
                    g.posture.detail
                } else {
                    "Session, revision, environment, or policy changed before confirm; acks cleared."
                        .into()
                });
                return None;
            }
            let use_live = !is_preview
                && s.wallet_sidecar_ready()
                && is_live_custody_clear_sign_op(&p.operation_kind);
            if p.rail == PrivateFundsRailId::PrivacyPoolsV2
                && !is_preview
                && (!use_live || p.prepared_pool.is_none() || s.ppv2_unknown_outcome_pending)
            {
                s.set_error("Refresh the wallet and prepare a fresh review.");
                return None;
            }
            if !use_live {
                if let Some((rev, eff)) = s.staged_effect.clone()
                    && rev == p.revision
                {
                    if let StagedConfirmEffect::MoneriumOrder {
                        idem,
                        cents,
                        is_prod,
                    } = eff
                        && let Err(err) =
                            s.monerium_ledger_for(is_prod).check_would_fit(&idem, cents)
                    {
                        s.set_error(err);
                        return None;
                    }
                    s.staged_effect = None;
                }
                s.record_local_preview(&p);
                s.clear_sign_dry_run_confirmed = true;
                s.set_status("Clear-Sign dry-run recorded (not broadcast).");
                return None;
            }
            let revoke = if p.operation_kind == "evm.allowance.revoke" {
                let (rev, StagedConfirmEffect::AllowanceRevoke { allowance_id }) =
                    s.staged_effect.as_ref()?
                else {
                    return None;
                };
                if *rev != p.revision || s.pending_revokes.contains_key(allowance_id) {
                    return None;
                }
                Some((allowance_id.clone(), s.wallet_public_address.clone()?))
            } else {
                None
            };
            let seq = s.next_async_seq();
            s.clear_sign_dispatch_gen = Some(seq);
            let hw = if p.operation_kind.starts_with("ppv2.") {
                None
            } else {
                s.selected_hardware_device()
            };
            let safe_passkey_signer = if p.operation_kind == "safe.v141.execTransaction"
                && s.safe_use_passkey
                && hw.is_none()
            {
                let raw = s.safe_passkey_signer_draft.trim();
                if raw.is_empty() {
                    s.set_error(
                        "Enter your SafeWebAuthnSigner contract address before signing with Passkey.",
                    );
                    finish_request(&mut s.clear_sign_dispatch_gen, seq);
                    return None;
                }
                Some(raw.to_owned())
            } else {
                None
            };
            s.set_status("Requested identity verification to sign and broadcast over Tor.");
            Some((
                s.ui_generation,
                seq,
                p,
                hw,
                safe_passkey_signer,
                revoke,
                s.clear_sign_acks.clone(),
            ))
        });
        cx.notify();
        let Some((ui_gen, seq, plan, selected_hw, safe_passkey_signer, revoke, acks)) = live_prep
        else {
            return;
        };

        let revision = plan.revision;
        let pool = plan.prepared_pool.is_some();
        let sgen = snap.service_generation;
        let epoch = snap.policy_epoch;
        let prompt = format!("Confirm it is you to authorize {}", plan.headline);
        let rx = svc.request_owner_presence_async(prompt, sgen);
        cx.spawn(async move |weak, cx| {
            let presence = match receive_presence(rx).await {
                Ok(p) => p,
                Err(message) => {
                    let _ = weak.update(cx, |this, cx| {
                        let restricted = this.is_any_break_ui_active(cx)
                            || !svc
                                .snapshot()
                                .is_ok_and(|now| session_current(&now, sgen, epoch, pool));
                        this.pf_update(cx, |s| {
                            let released = finish_request(&mut s.clear_sign_dispatch_gen, seq);
                            if released
                                && !restricted
                                && s.ui_generation == ui_gen
                                && s.clear_sign_revision == revision
                            {
                                s.set_error(message);
                            }
                        });
                    });
                    return;
                }
            };

            let proceed = weak
                .update(cx, |this, cx| {
                    let Ok(now) = this.service.snapshot() else {
                        this.pf_update(cx, |s| {
                            finish_request(&mut s.clear_sign_dispatch_gen, seq);
                        });
                        return false;
                    };
                    if !session_current(&now, sgen, epoch, pool) {
                        this.service
                            .teardown_custody_sidecars("Posture changed during Owner Presence");
                        this.pf_update(cx, |s| {
                            finish_request(&mut s.clear_sign_dispatch_gen, seq);
                        });
                        return false;
                    }
                    let preview = this.is_any_break_ui_active(cx);
                    let ok = with_window_state(cx, &win_id, |s| {
                        let all_acks = all_acknowledged(s, &plan);
                        let guard = eval_clear_sign_guard(
                            &svc,
                            s,
                            &plan,
                            now.service_generation,
                            now.policy_epoch,
                        );
                        let matches = !preview
                            && s.ui_generation == ui_gen
                            && s.clear_sign_dispatch_gen == Some(seq)
                            && s.active_modal == ActivePrivateModal::ClearSign
                            && s.clear_sign_revision == plan.revision
                            && s.clear_sign_mutated_banner.is_none()
                            && all_acks
                            && s.clear_sign_acks == acks
                            && (!pool || !s.ppv2_unknown_outcome_pending)
                            && !guard.stale
                            && !guard.posture_blocked
                            && !blocks_resubmit(
                                &plan,
                                plan_outcome(&svc, &plan, s.clear_sign_live_receipt.as_ref()).0,
                            )
                            && s.clear_sign_plan.as_ref() == Some(&plan);
                        if !matches {
                            finish_request(&mut s.clear_sign_dispatch_gen, seq);
                            return false;
                        }
                        if let Some((id, owner)) = &revoke {
                            use AllowanceBadgeState::{
                                BoundedActive, RevokePending, UnlimitedRisk,
                            };
                            let active = s.allowances.iter_mut().find(|a| {
                                a.id == *id && matches!(a.state, BoundedActive | UnlimitedRisk)
                            });
                            if let Some(item) = active
                                && s.wallet_public_address.as_ref() == Some(owner)
                                && s.allowance_chain_ids.get(id) == Some(&plan.chain_id)
                            {
                                s.pending_revokes.insert(id.clone(), (seq, item.state));
                                item.state = RevokePending;
                            } else {
                                finish_request(&mut s.clear_sign_dispatch_gen, seq);
                                s.set_error(
                                    "Wallet or approval changed. Scan USDC approvals again.",
                                );
                                return false;
                            }
                        }
                        s.clear_sign_live_receipt = None;
                        if pool {
                            s.ppv2_readiness = None;
                            s.wallet_views.pending = None;
                        }
                        s.set_status(
                            "Identity verified. Check Activity for the transaction status.",
                        );
                        true
                    });
                    cx.notify();
                    ok
                })
                .unwrap_or(false);
            if !proceed {
                return;
            }

            let svc_bg = svc.clone();
            let outcome = cx
                .background_executor()
                .spawn(async move {
                    svc_bg.dispatch_live_clear_sign_plan_ext(
                        &plan,
                        &presence,
                        &acks,
                        selected_hw.as_ref(),
                        None,
                        safe_passkey_signer.as_deref(),
                    )
                })
                .await;

            let _ = weak.update(cx, |this, cx| {
                let restricted = this.is_any_break_ui_active(cx)
                    || !svc
                        .snapshot()
                        .is_ok_and(|now| session_current(&now, sgen, epoch, pool));
                if restricted {
                    let released = with_window_state(cx, &win_id, |s| {
                        finish_request(&mut s.clear_sign_dispatch_gen, seq)
                    });
                    if released {
                        cx.notify();
                    }
                    return;
                }
                let applied = with_window_state(cx, &win_id, |s| {
                    let released = finish_request(&mut s.clear_sign_dispatch_gen, seq);
                    let current =
                        released && s.ui_generation == ui_gen && s.clear_sign_revision == revision;
                    if let Some((id, owner)) = &revoke {
                        if s.wallet_public_address.as_ref() != Some(owner) {
                            return false;
                        }
                        finish_revoke(s, id, seq, outcome.as_ref().ok(), revision);
                    }
                    if !current {
                        return released || revoke.is_some();
                    }
                    match outcome {
                        Ok(mut rec) => {
                            if let Some(ready) = rec.pool_readiness.take() {
                                s.apply_pool_readiness(*ready);
                            } else if pool && rec.stage == "outcome_unknown" {
                                s.ppv2_unknown_outcome_pending = true;
                            }
                            let is_failed =
                                matches!(rec.stage.as_str(), "failed" | "reverted_with_fees");
                            let keep_staged = is_failed
                                || matches!(
                                    rec.stage.as_str(),
                                    "awaiting_hardware_signature" | "expired"
                                );
                            if !keep_staged {
                                // Live outcomes are persisted as typed `ClearSignActivityRecord`
                                // rows in `DesktopService` before returning — never inserted into
                                // `dry_run_records` or flagged as `clear_sign_dry_run_confirmed`.
                                s.staged_effect = None;
                            }
                            if is_failed {
                                s.set_error(rec.summary.clone());
                            } else {
                                s.set_status(rec.summary.clone());
                            }
                            s.clear_sign_live_receipt = Some(rec);
                        }
                        Err(err) => s.set_error(err.to_string()),
                    }
                    true
                });
                if applied {
                    this.refresh_all_stores(cx);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Scans USB HID hardware signers off the UI thread via `cloak-wallet`'s `hardwareDevices` RPC.
    pub(super) fn scan_hardware_devices_live(&self, cx: &mut Context<Self>) {
        if self.is_any_break_ui_active(cx) {
            return;
        }
        let Ok(live) = self.service.snapshot() else {
            return;
        };
        if session_restricted(&live) {
            self.pf_update(cx, |s| {
                s.hw_scan_status = Some(
                    "USB hardware scan blocked while locked, Offline Session, or Local only."
                        .into(),
                );
            });
            return;
        }
        let (ui_gen, seq) = with_window_state(cx, &self.window_id, |s| {
            let seq = s.next_async_seq();
            s.hw_scan_gen = Some(seq);
            s.hw_scan_status = Some("Scanning USB HID devices via cloak-wallet…".into());
            (s.ui_generation, seq)
        });
        cx.notify();
        let svc = self.service.clone();
        let sgen = live.service_generation;
        let epoch = live.policy_epoch;
        cx.spawn(async move |weak, cx| {
            let res = cx
                .background_executor()
                .spawn(async move { svc.scan_hardware_devices(0) })
                .await;
            let _ = weak.update(cx, |this, cx| {
                let restricted = this.pf_posture_stale(sgen, epoch);
                this.pf_update(cx, |s| {
                    if !finish_request(&mut s.hw_scan_gen, seq) {
                        return;
                    }
                    if restricted || s.ui_generation != ui_gen {
                        s.hw_scan_status = None;
                        return;
                    }
                    s.hw_scanned_once = true;
                    match res {
                        Ok(report) => {
                            s.hw_sidecar_staged = Some(report.sidecar_staged);
                            s.hw_challenge_message = Some(report.challenge_message);
                            s.hw_derivation_path = Some(report.derivation_path);
                            s.hw_scan_status = Some(report.status_message);
                            s.hw_live_devices = report.devices;
                            if let Some(ref sel) = s.hw_selected_device_id
                                && !s
                                    .hw_live_devices
                                    .iter()
                                    .any(|d| &d.device_id == sel && d.version_allowed)
                            {
                                s.hw_selected_device_id = None;
                            }
                        }
                        Err(err) => {
                            s.hw_live_devices.clear();
                            s.hw_selected_device_id = None;
                            s.hw_scan_status = Some(err.to_string());
                        }
                    }
                });
            });
        })
        .detach();
    }

    fn render_hardware_signer_modal(
        &self,
        st: &PrivateFundsUiState,
        cx: &mut Context<Self>,
    ) -> Div {
        let break_mode = self.break_ui_mode(cx);
        let scanning = st.hw_scan_gen.is_some();
        let is_preview = break_mode != BreakUiMode::Normal;
        let device_row = |id: String, row: AnyElement| div().id(id).child(row).into_any_element();
        let (device_count, dev_rows): (usize, Vec<AnyElement>) = if is_preview {
            let devices = hardware_devices_for_mode(break_mode);
            let rows = devices
                .iter()
                .map(|d| {
                    let badge = if !d.allowed {
                        "Blocked"
                    } else {
                        pick(d.verified, "USB Verified", "Manual verify")
                    };
                    let title = format!("{} · {}", d.model, d.transport);
                    let detail = format!("{} — {}", d.firmware, d.note);
                    device_row(format!("hw-dev-{}", d.id), kv_sub(title, detail, badge, cx))
                })
                .collect();
            (devices.len(), rows)
        } else if st.hw_live_devices.is_empty() {
            let status = st.hw_scan_status.as_deref();
            let (title, detail, tag) = if st.hw_sidecar_staged == Some(false) {
                (
                    "Custody sidecar not staged",
                    status.unwrap_or(
                        "Install signed cloak-wallet binary to enumerate USB HID hardware signers.",
                    ),
                    "Not staged",
                )
            } else if st.hw_scanned_once {
                (
                    "No USB hardware wallet detected",
                    status.unwrap_or(
                        "Connect a Ledger or Trezor over USB cable, unlock the Ethereum app, and click Scan USB Devices.",
                    ),
                    "0 devices",
                )
            } else {
                (
                    "No USB HID hardware device scanned yet",
                    "Click Scan USB Devices to query cloak-wallet over direct USB HID (wireless bridges refused).",
                    "USB only",
                )
            };
            (0, vec![kv_sub(title, detail.to_owned(), tag, cx)])
        } else {
            let rows = st
                .hw_live_devices
                .iter()
                .enumerate()
                .map(|(idx, d)| {
                    let fw_sub = match (&d.app_version, &d.block_reason) {
                        (Some(app), Some(reason)) => {
                            format!("FW {} · App {app} — {reason}", d.firmware_version)
                        }
                        (Some(app), None) => format!("FW {} · App {app}", d.firmware_version),
                        (None, Some(reason)) => format!("FW {} — {reason}", d.firmware_version),
                        (None, None) => format!("FW {} · Verified USB HID", d.firmware_version),
                    };
                    let right = if d.version_allowed {
                        let dev_id = d.device_id.clone();
                        let is_sel = st.hw_selected_device_id.as_ref() == Some(&dev_id);
                        btn(
                            format!("hw-select-{idx}"),
                            pick(is_sel, "Selected for Clear-Sign", "Use USB Signer"),
                            if is_sel { Btn::Primary } else { Btn::Ghost },
                            false,
                            cx.listener(move |this, _, _, cx| {
                                this.pf_update(cx, |s| {
                                    let selected = &mut s.hw_selected_device_id;
                                    *selected = (selected.as_ref() != Some(&dev_id))
                                        .then(|| dev_id.clone());
                                });
                            }),
                        )
                        .into_any_element()
                    } else {
                        status_pill("Blocked", NoticeTone::ErrorRed, cx).into_any_element()
                    };
                    let title = format!("{} {} · {}", d.vendor, d.model, d.transport);
                    device_row(format!("hw-dev-{idx}"), pf_row(title, fw_sub, right, cx))
                })
                .collect();
            (st.hw_live_devices.len(), rows)
        };
        let scan_btn = btn(
            "pf-hw-scan-usb",
            pick(scanning, "Scanning USB…", "Scan USB Devices"),
            Btn::Primary,
            scanning || self.is_any_break_ui_active(cx),
            cx.listener(|this, _, _, cx| this.scan_hardware_devices_live(cx)),
        )
        .into_any_element();
        col()
            .child(banner(
                NoticeTone::SecurityOrange,
                "Honest Hardware Protocol Boundary",
                HARDWARE_SIGNER_BOUNDARY_NOTICE,
                cx,
            ))
            .child(header_bar(
                format!(
                    "Detected Devices ({})",
                    human_plural(device_count, "device", "devices")
                ),
                st.hw_derivation_path
                    .as_ref()
                    .map(|p| format!("Derivation {p} · USB HID only").into()),
                Some(scan_btn),
                cx,
            ))
            .when_some(st.hw_scan_status.clone(), |el, msg| {
                let tone = if st.hw_sidecar_staged == Some(false) {
                    NoticeTone::SecurityOrange
                } else if st.hw_live_devices.iter().any(|d| d.version_allowed) {
                    NoticeTone::LiveGreen
                } else {
                    NoticeTone::Neutral
                };
                el.child(banner(tone, "USB HID Scan Status", msg, cx))
            })
            .child(action_group(
                "private-hw-devices-group",
                "USB HID Hardware Devices",
                None,
                dev_rows,
                cx,
            ))
            .child(section_kv(
                "private-hw-min-fw",
                "Minimum Firmware Policy",
                None,
                [
                    (
                        "Ledger Nano S",
                        "End-of-life hardware blocked from derivation & clear-sign",
                        "Blocked (EOL)",
                    ),
                    (
                        "Ledger Nano S Plus / X / Stax / Flex",
                        "USB cable only · Ethereum App >= 1.11.0",
                        "USB HID",
                    ),
                    (
                        "Trezor One / T / Safe 3 / Safe 5",
                        "USB HID messages 452/464 vector-verified",
                        "USB HID",
                    ),
                ],
                cx,
            ))
    }

    fn scan_allowances_over_tor(&self, custom_only: bool, cx: &mut Context<Self>) {
        if self.is_any_break_ui_active(cx) {
            return;
        }
        let Ok(live) = self.service.snapshot() else {
            return;
        };
        if session_restricted(&live) || !live.tor_available {
            self.pf_update(cx, |s| {
                s.allowance_scan_status = Some(
                    "Unlock Private Funds and connect to the Tor proxy to scan approvals.".into(),
                );
            });
            return;
        }
        let prep = with_window_state(cx, &self.window_id, |s| {
            let targets = if custom_only {
                let tok = match parse_nonzero_evm_addr(&s.custom_allowance_token_draft) {
                    Ok(a) => a,
                    Err(e) => {
                        s.allowance_scan_status =
                            Some(format!("Custom token address invalid: {e}"));
                        return None;
                    }
                };
                let sp = match parse_nonzero_evm_addr(&s.custom_allowance_spender_draft) {
                    Ok(a) => a,
                    Err(e) => {
                        s.allowance_scan_status =
                            Some(format!("Custom spender address invalid: {e}"));
                        return None;
                    }
                };
                vec![CustomAllowanceTarget {
                    token: tok,
                    spender: sp,
                    token_symbol: None,
                    token_decimals: None,
                    spender_label: None,
                }]
            } else {
                Vec::new()
            };
            let seq = s.next_async_seq();
            s.allowance_scan_gen = Some(seq);
            s.allowance_scan_status = Some(
                pick(
                    custom_only,
                    "Checking custom ERC-20 approval over Tor…",
                    "Checking USDC approvals over Tor…",
                )
                .into(),
            );
            Some((
                s.ui_generation,
                seq,
                s.wallet_public_address.clone(),
                targets,
            ))
        });
        cx.notify();
        let Some((ui_gen, seq, owner, targets)) = prep else {
            return;
        };
        let svc = self.service.clone();
        let sgen = live.service_generation;
        let epoch = live.policy_epoch;
        let owner_req = owner.clone();
        cx.spawn(async move |weak, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    svc.scan_token_allowances_with_targets(owner_req.as_deref(), &targets)
                })
                .await;
            let _ = weak.update(cx, |this, cx| {
                let live = this
                    .service
                    .snapshot()
                    .is_ok_and(|now| session_current(&now, sgen, epoch, true));
                this.pf_update(cx, |s| {
                    if !finish_request(&mut s.allowance_scan_gen, seq) {
                        return;
                    }
                    if !live || s.ui_generation != ui_gen || s.wallet_public_address != owner {
                        s.allowance_scan_status = None;
                        return;
                    }
                    match res {
                        Ok(entries) => apply_allowance_scan(s, entries),
                        Err(err) => s.allowance_scan_status = Some(err.to_string()),
                    }
                });
            });
        })
        .detach();
    }

    fn render_allowance_manager_modal(
        &self,
        st: &PrivateFundsUiState,
        tor_available: bool,
        offline_or_local: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let break_mode = self.break_ui_mode(cx);
        let items = allowances_for_mode(&st.allowances, break_mode);
        let total = items.len();
        let is_preview = break_mode != BreakUiMode::Normal;
        let needs_wallet =
            !is_preview && !self.service.is_fixture_mode() && st.wallet_public_address.is_none();
        let weak_self = cx.weak_entity();
        let scanning = st.allowance_scan_gen.is_some();
        let scan_btn = btn(
            "pf-allow-scan-tor",
            pick(scanning, "Scanning Tor…", "Scan Allowances (Tor)"),
            Btn::Primary,
            offline_or_local || !tor_available || scanning || self.is_any_break_ui_active(cx),
            cx.listener(|this, _, _, cx| this.scan_allowances_over_tor(false, cx)),
        )
        .into_any_element();
        let custom_scan_btn = btn(
            "pf-allow-scan-custom-tor",
            pick(scanning, "Scanning…", "Scan Custom (Tor)"),
            Btn::Ghost,
            offline_or_local || !tor_available || scanning || self.is_any_break_ui_active(cx),
            cx.listener(|this, _, _, cx| this.scan_allowances_over_tor(true, cx)),
        );
        let custom_strip = if let Some(inputs) = st.inputs.as_ref() {
            input_strip(
                h_flex()
                    .w_full()
                    .gap_1p5()
                    .items_center()
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(120.))
                            .child(Input::new(&inputs.custom_token).small()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(120.))
                            .child(Input::new(&inputs.custom_spender).small()),
                    )
                    .child(custom_scan_btn),
            )
            .into_any_element()
        } else {
            input_strip(btn(
                "pf-allow-init-custom-inputs",
                "Scan Custom Token & Spender…",
                Btn::Ghost,
                false,
                cx.listener(|this, _, window, cx| {
                    ensure_window_inputs(window, cx, &this.window_id);
                    cx.notify();
                }),
            ))
            .into_any_element()
        };
        let allowance_row = move |idx: usize, cx: &App| {
            use AllowanceBadgeState::*;
            let item = &items[idx];
            let tone = match item.state {
                UnlimitedRisk => NoticeTone::ErrorRed,
                BoundedActive => NoticeTone::InfoBlue,
                RevokePending => NoticeTone::SecurityOrange,
                RevokedVerified => NoticeTone::LiveGreen,
            };
            let can_rev = !offline_or_local
                && !needs_wallet
                && (tor_available || is_preview)
                && !matches!(item.state, RevokedVerified | RevokePending);
            let (target, weak) = (item.clone(), weak_self.clone());
            let badge =
                status_pill(item.state.label(), tone, cx).id(format!("modal-allow-badge-{idx}"));
            let revoke = btn(
                format!("modal-allow-revoke-{idx}"),
                "Revoke…",
                Btn::Primary,
                !can_rev,
                move |_, window, cx| {
                    let _ = weak.update(cx, |this, cx| {
                        this.stage_allowance_revoke(&target, window, cx)
                    });
                },
            );
            let amount = middle_truncate(&item.amount_display, 26);
            let address = middle_truncate(&item.spender_address, 12);
            vlist_row(
                format!("modal-allow-{idx}"),
                66.0,
                cx.theme().border,
                end_truncate(&item.spender_label, 32),
                Some(format!("{amount} · {address}").into()),
                h_flex().gap_1p5().items_center().child(badge).child(revoke),
                cx,
            )
        };
        let list_el = list_or_notice(
            total == 0,
            "No token approvals loaded",
            "Scan the wallet’s default USDC spenders or enter any custom ERC-20 token + spender pair above.",
            cx,
            |cx| {
                let scroll = st.modal_allowance_scroll.0.borrow().base_handle.clone();
                let top = -scroll.offset().y;
                virtual_list_frame(
                    "private-modal-allowance-frame",
                    264.0,
                    uniform_list(
                        "private-modal-allowance-list",
                        total,
                        move |range, _, cx| range.map(|idx| allowance_row(idx, cx)).collect(),
                    )
                    .track_scroll(&st.modal_allowance_scroll)
                    .size_full(),
                    cx,
                )
                .on_scroll(move |event, window, cx| {
                    // Let the page scroll only when the list has reached that edge.
                    let dy = event.delta.pixel_delta(window.line_height()).y;
                    if (dy < px(0.) && top < scroll.max_offset().y) || (dy > px(0.) && top > px(0.))
                    {
                        cx.stop_propagation();
                    }
                })
            },
        );

        col()
            .child(header_bar(
                "Token Allowances",
                Some(
                    pick(
                        needs_wallet && total > 0,
                        "Open the wallet and scan again before revoking an approval.",
                        "Scans default USDC spenders or any custom ERC-20 token + spender over Tor.",
                    )
                    .into(),
                ),
                Some(scan_btn),
                cx,
            ))
            .child(custom_strip)
            .when_some(st.allowance_scan_status.clone(), |el, msg| {
                el.child(banner(NoticeTone::Neutral, "Allowance Scan", msg, cx))
            })
            .child(list_el)
    }

    fn seed_note(&self, note: &str, cx: &mut Context<Self>) {
        self.pf_update(cx, |s| s.seed_status_note = Some(note.into()));
    }

    fn run_presence_gated_seed_op<F, T, Apply>(
        &self,
        prompt: &'static str,
        require_tor: bool,
        import_generation: Option<u64>,
        work: F,
        apply: Apply,
        cx: &mut Context<Self>,
    ) where
        F: FnOnce(DesktopService, PresenceEvidence) -> Result<T, ServiceError> + Send + 'static,
        T: Send + 'static,
        Apply: FnOnce(&mut PrivateFundsUiState, T) -> String + 'static,
    {
        let Ok(live) = self.service.snapshot() else {
            return;
        };
        if session_restricted(&live) {
            return self.seed_note(
                "Seed and recovery operations require an unlocked session (not Local only / Offline).",
                cx,
            );
        }
        if require_tor && !live.tor_available {
            return self.seed_note(
                "Connect to the Private Funds Tor proxy before opening or restoring a seed.",
                cx,
            );
        }
        let win_id = self.window_id.clone();
        let (ui_gen, seq) = with_window_state(cx, &win_id, |s| {
            let seq = s.next_async_seq();
            s.seed_busy_gen = Some(seq);
            s.seed_status_note = Some("Confirm your identity to continue…".into());
            (s.ui_generation, seq)
        });
        let current = move |s: &PrivateFundsUiState| {
            s.ui_generation == ui_gen
                && s.active_modal == ActivePrivateModal::SeedRecovery
                && import_generation.is_none_or(|g| g == s.import_generation)
        };
        cx.notify();
        let svc = self.service.clone();
        let sgen = live.service_generation;
        let epoch = live.policy_epoch;
        let rx = svc.request_owner_presence_async(prompt, sgen);
        cx.spawn(async move |weak, cx| {
            let presence = match receive_presence(rx).await {
                Ok(p) => p,
                Err(message) => {
                    let _ = weak.update(cx, |this, cx| {
                        let restricted = this.pf_posture_stale(sgen, epoch);
                        this.pf_update(cx, |s| {
                            if finish_request(&mut s.seed_busy_gen, seq) {
                                s.seed_status_note = (!restricted && current(s)).then_some(message);
                            }
                        });
                    });
                    return;
                }
            };
            let still_live = weak
                .update(cx, |this, cx| {
                    let live = this
                        .service
                        .snapshot()
                        .is_ok_and(|now| session_current(&now, sgen, epoch, require_tor));
                    let proceed = with_window_state(cx, &win_id, |s| {
                        if s.seed_busy_gen != Some(seq) {
                            return false;
                        }
                        if !live || !current(s) {
                            s.seed_busy_gen = None;
                            s.seed_status_note = None;
                            return false;
                        }
                        if import_generation.is_some() {
                            clear_wallet_reviews(s);
                            wipe_opt_secret(&mut s.railgun_viewing_key_revealed);
                            s.wallet_chain_id = None;
                            s.wallet_public_address = None;
                            s.wallet_private_address = None;
                            s.rails_runtime.wallet_session = None;
                            s.rails_status_gen = None;
                            use PrivateFundsRailId as R;
                            s.rails_runtime.rails.retain(|row| {
                                !matches!(
                                    row.rail,
                                    R::Railgun | R::PrivacyPoolsV2 | R::NativeSignerDefi | R::Zama
                                )
                            });
                        }
                        true
                    });
                    cx.notify();
                    proceed
                })
                .unwrap_or(false);
            if !still_live {
                return;
            }
            let svc_bg = svc.clone();
            let res = cx
                .background_executor()
                .spawn(async move { work(svc_bg, presence) })
                .await;
            let _ = weak.update(cx, |this, cx| {
                let restricted = this.pf_posture_stale(sgen, epoch);
                let should_refresh = with_window_state(cx, &win_id, |s| {
                    if !finish_request(&mut s.seed_busy_gen, seq) {
                        return false;
                    }
                    if restricted || !current(s) {
                        s.seed_status_note = None;
                        return false;
                    }
                    let refresh = res.is_ok() || import_generation.is_some();
                    s.seed_status_note = Some(match res {
                        Ok(value) => apply(s, value),
                        Err(err) => err.to_string(),
                    });
                    refresh
                });
                if should_refresh {
                    this.refresh_private_rails_runtime_status(cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn take_and_clear_seed_draft(
        &self,
        words: usize,
        invalid: &'static str,
        cx: &mut Context<Self>,
    ) -> Option<ZeroizingText> {
        let val = with_window_state(cx, &self.window_id, |s| {
            let out = ZeroizingText::new(s.seed_import_draft.trim().to_owned());
            wipe_secret_string(&mut s.seed_import_draft);
            s.pending_input_sync = Some(s.active_rail);
            out
        });
        cx.notify();
        if val.split_whitespace().count() != words {
            drop(val);
            self.seed_note(invalid, cx);
            return None;
        }
        Some(val)
    }

    fn take_and_clear_passphrase_draft(&self, cx: &mut Context<Self>) -> ZeroizingText {
        let val = with_window_state(cx, &self.window_id, |s| {
            let out = ZeroizingText::new(s.vault_passphrase_draft.clone());
            wipe_secret_string(&mut s.vault_passphrase_draft);
            s.pending_input_sync = Some(s.active_rail);
            out
        });
        cx.notify();
        val
    }

    fn export_recovery_backup(&self, is_zcash: bool, cx: &mut Context<Self>) {
        let pass = self.take_and_clear_passphrase_draft(cx);
        if pass.trim().chars().count() < 12 {
            drop(pass);
            let message = pick(
                is_zcash,
                "Enter a passphrase of at least 12 characters for .cloakzcash export.",
                "Enter a backup passphrase of at least 12 characters first.",
            );
            return self.seed_note(message, cx);
        }
        self.run_presence_gated_seed_op(
            pick(
                is_zcash,
                "Confirm it is you to export an encrypted 0600 Zcash recovery backup.",
                "Confirm it is you to export an encrypted 0600 .cloakvault backup.",
            ),
            false,
            None,
            move |svc, pres| {
                if is_zcash {
                    svc.export_zcash_recovery_backup(&pass, &pres)
                } else {
                    svc.export_cloakvault_backup(&pass, &pres)
                }
            },
            |s, backup| {
                let status = format!("{} (SHA-256 {}…)", backup.summary, backup.sha256_prefix);
                s.vault_last_backup = Some(backup);
                status
            },
            cx,
        );
    }

    fn render_revealed_seed_row(
        &self,
        phrase: &str,
        offline_or_local: bool,
        is_zcash: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (id_prefix, heading, phrase_label) = if is_zcash {
            (
                "pf-seed-zcash",
                "24-Word Zcash Orchard Seed (Volatile RAM Only)",
                "24-word Zcash phrase",
            )
        } else {
            (
                "pf-seed-evm",
                "12-Word EVM Shielded Seed (Volatile RAM Only)",
                "12-word phrase",
            )
        };
        selectable_row(
            format!("{id_prefix}-revealed"),
            heading,
            phrase.to_owned(),
            true,
            btn_pair(
                btn(
                    format!("{id_prefix}-copy"),
                    "Copy (Auto-Scrub)",
                    Btn::Ghost,
                    offline_or_local,
                    cx.listener(move |this, _, _, cx| {
                        let wid = this.window_id.clone();
                        let maybe = with_window_state(cx, &wid, |s| {
                            let src = if is_zcash {
                                &s.zcash_seed_revealed
                            } else {
                                &s.seed_phrase_revealed
                            };
                            src.clone().map(ZeroizingText::new)
                        });
                        if let Some(secret) = maybe {
                            copy_owned_secret_to_clipboard(cx, &wid, &this.service, &secret);
                            this.pf_update(cx, |s| {
                                s.seed_status_note = Some(format!(
                                    "Copied {phrase_label} to Cloak-owned clipboard \
                                     (auto-scrubs in 30s or on close/lock)."
                                ));
                            });
                        }
                    }),
                ),
                btn(
                    format!("{id_prefix}-hide"),
                    "Hide & Wipe",
                    Btn::Danger,
                    false,
                    cx.listener(move |this, _, _, cx| {
                        let wid = this.window_id.clone();
                        scrub_owned_clipboard_if_matching(cx, &wid, None, &this.service);
                        this.pf_update(cx, |s| {
                            if is_zcash {
                                wipe_opt_secret(&mut s.zcash_seed_revealed);
                            } else {
                                wipe_opt_secret(&mut s.seed_phrase_revealed);
                            }
                            s.seed_status_note = Some(format!(
                                "Wiped {phrase_label} from RAM and owned clipboard."
                            ));
                        });
                    }),
                ),
            ),
            cx,
        )
    }

    fn create_recovery_seed(&self, is_zcash: bool, cx: &mut Context<Self>) {
        if is_zcash {
            self.run_presence_gated_seed_op(
                "Confirm it is you to create an isolated 24-word Zcash Orchard seed.",
                false,
                None,
                |svc, pres| svc.create_zcash_seed(&pres),
                |s, mut created| {
                    let m24 = std::mem::take(&mut created.mnemonic24);
                    let ua = std::mem::take(&mut created.unified_address);
                    s.zcash_seed_revealed = Some(m24);
                    s.zcash_unified_address = (!ua.is_empty()).then_some(ua);
                    s.zcash_spendable_zatoshis = 0;
                    s.zcash_unknown_outcome_txs.clear();
                    s.zcash_synced_height = 0;
                    s.zcash_tip_height = 0;
                    format!(
                        "Created 24-word Zcash Orchard seed (birthday {}). Record offline, then wipe.",
                        created.birthday_height
                    )
                },
                cx,
            );
        } else {
            self.run_presence_gated_seed_op(
                "Confirm it is you to generate a 12-word EVM shielded seed.",
                false,
                None,
                |svc, pres| svc.create_evm_shielded_seed(&pres),
                |s, mut created| {
                    let phrase = std::mem::take(&mut created.phrase);
                    s.seed_phrase_revealed = Some(phrase);
                    format!(
                        "Generated {}-word EVM seed in volatile RAM. Record it offline, then wipe.",
                        created.word_count
                    )
                },
                cx,
            );
        }
    }

    fn open_recovery_seed(&self, is_zcash: bool, cx: &mut Context<Self>) {
        let words = if is_zcash { 24 } else { 12 };
        let invalid = pick(
            is_zcash,
            "Enter an exact 24-word Zcash recovery phrase above first.",
            "Enter an exact 12-word EVM recovery phrase above first.",
        );
        let Some(phrase) = self.take_and_clear_seed_draft(words, invalid, cx) else {
            return;
        };
        if is_zcash {
            self.run_presence_gated_seed_op(
                "Confirm it is you to restore a 24-word Zcash Orchard wallet over Tor.",
                true,
                None,
                move |svc, pres| svc.restore_zcash_seed(&phrase, None, &pres),
                |s, restored| {
                    s.zcash_unified_address =
                        (!restored.unified_address.is_empty()).then_some(restored.unified_address);
                    s.zcash_synced_height = 0;
                    s.zcash_tip_height = 0;
                    s.zcash_spendable_zatoshis = 0;
                    s.zcash_unknown_outcome_txs = restored.pending_txids;
                    format!(
                        "Restored Zcash Orchard wallet ({}, birthday {}). Balance unknown until synced.",
                        restored.network, restored.birthday_height
                    )
                },
                cx,
            );
        } else {
            let (chain_id, generation) = with_window_state(cx, &self.window_id, |s| {
                (s.seed_evm_chain_id, s.import_generation)
            });
            self.run_presence_gated_seed_op(
                "Confirm it is you to import and open a 12-word EVM wallet over Tor.",
                true,
                Some(generation),
                move |svc, pres| svc.import_evm_shielded_seed(&phrase, chain_id, &pres),
                |s, opened| {
                    s.wallet_chain_id = Some(opened.chain_id);
                    s.wallet_public_address = opened.public_address.clone();
                    s.wallet_private_address = (!opened.private_address.is_empty())
                        .then_some(opened.private_address.clone());
                    format!(
                        "Opened EVM shielded wallet {} (chain {}, block {}).",
                        opened.wallet_id, opened.chain_id, opened.synced_block
                    )
                },
                cx,
            );
        }
    }

    fn restore_recovery_backup(&self, cx: &mut Context<Self>) {
        let pass = self.take_and_clear_passphrase_draft(cx);
        let raw_path = with_window_state(cx, &self.window_id, |s| {
            s.vault_restore_path_draft.trim().to_owned()
        });
        if raw_path.is_empty() || pass.trim().is_empty() {
            drop(pass);
            return self.seed_note(
                "Enter both the .cloakvault file path and passphrase above.",
                cx,
            );
        }
        let path = PathBuf::from(raw_path);
        self.run_presence_gated_seed_op(
            "Confirm it is you to decrypt and restore a .cloakvault backup.",
            false,
            None,
            move |svc, pres| svc.restore_cloakvault_backup(&path, &pass, &pres),
            |s, restored| {
                if restored.imported_count > 0 {
                    clear_wallet_reviews(s);
                }
                format!(
                    "Restored {} wallet(s) ({} duplicate skipped; {} total in store).",
                    restored.imported_count, restored.skipped_duplicates, restored.total_wallets
                )
            },
            cx,
        );
    }

    fn render_seed_recovery_modal(
        &self,
        st: &PrivateFundsUiState,
        tor_available: bool,
        offline_or_local: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let gated =
            offline_or_local || st.seed_busy_gen.is_some() || self.is_any_break_ui_active(cx);
        let input_field =
            |width: f32, input: Input| div().flex_1().min_w(px(width)).max_w_full().child(input);
        let inp_row = match st.inputs.as_ref() {
            Some(inp) => col()
                .when(st.pending_modal_focus, |el| {
                    // Inputs outlive this dialog. A reveal applies to this opening only.
                    let fields = [inp.seed_import.clone(), inp.vault_passphrase.clone()];
                    el.child(cloak_ui_kit::window_mount_hook(move |window, cx| {
                        for field in fields {
                            field.update(cx, |input, cx| input.set_masked(true, window, cx));
                        }
                    }))
                })
                .child(input_strip(input_field(
                    240.,
                    Input::new(&inp.seed_import)
                        .id("pf-seed-import-input")
                        .mask_toggle(),
                )))
                .child(input_strip(
                    wrap_bar()
                        .flex_1()
                        .child(input_field(
                            160.,
                            Input::new(&inp.vault_passphrase)
                                .id("pf-vault-passphrase-input")
                                .mask_toggle(),
                        ))
                        .child(input_field(
                            180.,
                            Input::new(&inp.vault_path).id("pf-vault-path-input"),
                        )),
                ))
                .into_any_element(),
            None => input_strip(btn(
                "pf-seed-init-inputs",
                "Open Recovery Input Fields…",
                Btn::Ghost,
                false,
                cx.listener(|this, _, w, cx| {
                    let wid = this.window_id.clone();
                    ensure_window_inputs(w, cx, &wid);
                    cx.notify();
                }),
            )),
        };

        let mut seed_row = |is_zcash: bool| {
            let (phrase, title, detail, (create_id, create_label, style), (open_id, open_label)) =
                if is_zcash {
                    (
                        &st.zcash_seed_revealed,
                        "24-Word Zcash Orchard Seed (cloak-zcash-wallet)",
                        "Isolated Zcash Orchard mnemonic (separate from EVM; transparent t-addresses blocked).",
                        ("pf-seed-zcash-create", "Create 24-Word Seed", Btn::Ghost),
                        ("pf-seed-zcash-restore", "Restore 24-Word (Tor)"),
                    )
                } else {
                    (
                        &st.seed_phrase_revealed,
                        "12-Word EVM Shielded Seed (cloak-wallet)",
                        "Generated via verified custody sidecar; zero plaintext seed written to disk or logs.",
                        ("pf-seed-evm-create", "Create 12-Word Seed", Btn::Primary),
                        ("pf-seed-evm-import", "Import & Open (Tor)"),
                    )
                };
            if let Some(phrase) = phrase {
                return self.render_revealed_seed_row(phrase, offline_or_local, is_zcash, cx);
            }
            let create = btn(
                create_id,
                create_label,
                style,
                gated,
                cx.listener(move |this, _, _, cx| this.create_recovery_seed(is_zcash, cx)),
            );
            let restore = btn(
                open_id,
                open_label,
                Btn::Ghost,
                gated || !tor_available,
                cx.listener(move |this, _, _, cx| this.open_recovery_seed(is_zcash, cx)),
            );
            pf_row(title, detail, btn_pair(create, restore), cx)
        };
        let evm = seed_row(false);
        let zcash = seed_row(true);
        let backup =
            |id: &'static str, label: &'static str, style, run: fn(&Self, &mut Context<Self>)| {
                btn(
                    id,
                    label,
                    style,
                    gated,
                    cx.listener(move |this, _, _, cx| run(this, cx)),
                )
            };
        let vault_rows = vec![
            evm,
            zcash,
            pf_row(
                "Encrypted .cloakvault Backup (PBKDF2 600k + ChaCha20-Poly1305)",
                "Exports owner-only 0600 encrypted archive into Cloak's backups folder; zero plaintext secrets.",
                btn_pair(
                    backup(
                        "pf-vault-export",
                        "Export .cloakvault (0600)",
                        Btn::Primary,
                        |this, cx| this.export_recovery_backup(false, cx),
                    ),
                    backup(
                        "pf-vault-restore",
                        "Restore .cloakvault",
                        Btn::Ghost,
                        Self::restore_recovery_backup,
                    ),
                ),
                cx,
            ),
            pf_row(
                "Encrypted 0600 Zcash Recovery Envelope",
                "Exports an encrypted .cloakzcash recovery file via cloak-zcash-wallet using the passphrase above.",
                backup(
                    "pf-seed-zcash-export",
                    "Export .cloakzcash",
                    Btn::Ghost,
                    |this, cx| this.export_recovery_backup(true, cx),
                ),
                cx,
            ),
        ];

        let mut body = col()
            .child(banner(
                NoticeTone::SecurityOrange,
                "Fresh OS Owner Presence & Zero Plaintext Disk Storage",
                "Every seed creation, import, and encrypted backup export requires fresh Owner Presence. \
                 Revealed seeds stay strictly in volatile RAM and wipe on close, lock, or rail switch.",
                cx,
            ))
            .when_some(st.seed_status_note.clone(), |el, note| {
                el.child(banner(NoticeTone::InfoBlue, "Vault & Seed Status", note, cx))
            })
            .child(choice_bar(
                "pf-seed-evm-chain",
                st.seed_evm_chain_id,
                &[
                    (11_155_111, "Sepolia (Testnet)"),
                    (1, "Ethereum"),
                    (8_453, "Base"),
                ],
                &self.window_id,
                PrivateFundsUiState::select_import_chain,
                cx,
            ))
            .child(inp_row)
            .child(grouped_rows("private-seed-recovery-group", vault_rows, cx));

        if let Some(ref bkp) = st.vault_last_backup {
            body = body.child(selectable_row(
                "pf-vault-last-backup",
                "Latest Encrypted 0600 Backup",
                format!("{} · SHA-256 {}…", bkp.path, bkp.sha256_prefix),
                true,
                quiet_value(human_plural(bkp.entry_count, "entry", "entries"), cx),
                cx,
            ));
        }

        body
    }

    fn render_privacy_audit_modal(
        &self,
        st: &PrivateFundsUiState,
        tor_available: bool,
        offline_or_local: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let connection = if offline_or_local {
            "Offline"
        } else {
            pick(tor_available, "Proxy reachable", "Tor required")
        };
        let fixture = self.service.is_fixture_mode();
        let preview = self.break_ui_mode(cx) != BreakUiMode::Normal;
        let blocked = offline_or_local || !tor_available || st.privacy_shield_hidden;
        let views = &st.wallet_views;
        let detail = if blocked {
            "Unlock Private Funds, show balances and connect through Tor."
        } else if fixture {
            "Fixture preview. Settle a Fund AI sample to add a test vault."
        } else if preview {
            "Leave the preview to check wallet balances."
        } else if st.wallet_chain_id.is_none() {
            "Open a wallet in Vault & Seed to check balances."
        } else if views.vaults.as_ref().is_some_and(|rows| rows.is_empty()) {
            "No one-time vaults in this wallet."
        } else {
            "Check balances over Tor. Sweep previews never move funds."
        };
        let probing = matches!(views.pending, Some((WalletRead::Vaults, _)));
        let body = col().child(pf_row(
            "One-time vaults",
            detail,
            btn(
                "pf-audit-refresh",
                pick(probing, "Refreshing…", "Refresh vaults"),
                Btn::Ghost,
                blocked
                    || views.pending.is_some()
                    || (!fixture && (preview || st.wallet_chain_id.is_none())),
                cx.listener(|this, _, _, cx| {
                    #[cfg(any(test, feature = "fixture-pilot"))]
                    if this.service.is_fixture_mode() {
                        this.pf_update(cx, |s| {
                            for state in s.fixture_vaults.values_mut() {
                                if *state == FixtureSweep::ReadFailed {
                                    *state = FixtureSweep::Pending;
                                }
                            }
                        });
                        return;
                    }
                    this.load_wallet_view(
                        WalletRead::Vaults,
                        DesktopService::ephemeral_vaults,
                        |s, vaults| s.wallet_views.vaults = Some(vaults.into()),
                        cx,
                    );
                }),
            ),
            cx,
        ));
        let body = body.when(!blocked && !fixture && !preview, |mut body| {
            for vault in views.vaults.as_deref().unwrap_or_default() {
                let index = vault.address_index;
                let checking =
                    matches!(views.pending, Some((WalletRead::Sweep(i), _)) if i == index);
                let action = wrap_bar().when_some(vault.sweep_request_id, |bar, id| {
                    bar.child(btn(
                        format!("pf-sweep-preview-{index}"),
                        pick(checking, "Checking…", "Preview sweep to my pool"),
                        Btn::Ghost,
                        views.pending.is_some(),
                        cx.listener(move |this, _, _, cx| {
                            this.load_wallet_view(
                                WalletRead::Sweep(index),
                                move |svc| svc.simulate_owner_pool_sweep(index, id),
                                |s, simulation| s.wallet_views.sweep = Some(simulation),
                                cx,
                            );
                        }),
                    ))
                });
                let mut detail = format!(
                    "{} · {}",
                    vault.ephemeral_address,
                    super::models::vault_summary(vault)
                );
                if let Some(sim) = views.sweep.as_ref().filter(|v| v.address_index == index) {
                    detail.push_str(&format!(
                        " · Preview only · {} {} to your {} pool. Exact fees unavailable.",
                        sim.amount_decimal, sim.symbol, sim.pool
                    ));
                }
                body = body.child(selectable_row(
                    format!("pf-vault-{index}"),
                    format!("Vault #{index}"),
                    detail,
                    true,
                    action,
                    cx,
                ));
            }
            body
        });
        #[cfg(any(test, feature = "fixture-pilot"))]
        let body = body.when(!blocked && fixture, |body| {
            body.children(
                st.fixture_vaults
                    .iter()
                    .map(|(&id, &state)| self.fixture_sweep_row(id, state, cx)),
            )
        });
        let reads = pick(
            tor_available && !offline_or_local,
            "Tor available",
            "Blocked",
        );
        let checks = [
            ("Wallet storage", "Owner-only encrypted files", "Policy"),
            ("Proof files", "Hash check before use", "On demand"),
            ("Private Funds Tor", "Separate from AI traffic", connection),
            ("Network reads", "Multiple providers over Tor", reads),
            ("Proofs", "Local proofs and bulk screening", "Policy"),
        ];
        body.child(section_kv(
            "private-audit-checklist",
            "Privacy checks",
            None,
            checks,
            cx,
        ))
    }

    #[cfg(any(test, feature = "fixture-pilot"))]
    fn fixture_sweep_row(
        &self,
        id: uuid::Uuid,
        state: FixtureSweep,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        use FixtureSweep::*;
        let (status, actions): (_, &[(&str, FixtureSweep)]) = match state {
            Ready => ("Ready", &[("Simulate sweep to my pool", Pending)]),
            ReadFailed => ("Balance read failed", &[("Retry read", Pending)]),
            Reverted => ("Reverted · Balance remains in vault", &[]),
            Confirmed => ("Confirmed in your test pool", &[]),
            Pending => (
                "Pending",
                &[
                    ("Confirm", Confirmed),
                    ("Revert", Reverted),
                    ("Fail read", ReadFailed),
                ],
            ),
        };
        // One owner-pool simulation per one-time vault. A retry only re-reads that request.
        let request = format!("sweep-{id}");
        let buttons = wrap_bar().children(actions.iter().map(|&(label, next)| {
            act_btn(
                format!("{request}-{label}"),
                label.to_owned(),
                Btn::Ghost,
                cx.listener(move |this, _, _, cx| {
                    this.pf_update(cx, |s| {
                        if let Some(current) = s.fixture_vaults.get_mut(&id)
                            && *current == state
                        {
                            *current = next;
                        }
                    });
                }),
            )
        }));
        pf_row(format!("Simulated vault · {status}"), request, buttons, cx)
    }

    pub(super) fn stage_allowance_revoke(
        &mut self,
        item: &AllowanceItem,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let win_id = self.window_id.clone();
        ensure_window_inputs(window, cx, &win_id);
        let error =
            |msg: &'static str, cx: &mut Context<Self>| self.pf_update(cx, |s| s.set_error(msg));
        let Ok(sp_bytes) = parse_eip55_or_hex_address(&item.spender_address) else {
            return error("Invalid spender address for allowance revoke.", cx);
        };
        if sp_bytes == [0u8; 20] {
            return error("Zero spender address is blocked.", cx);
        }
        let Ok(token_addr) = parse_nonzero_evm_addr(&item.token_address) else {
            return error("Invalid or zero token address for allowance revoke.", cx);
        };
        let sp: String = sp_bytes.iter().map(|b| format!("{b:02x}")).collect();
        let Some(chain_id) = with_window_state(cx, &win_id, |s| {
            s.clear_sign_live_receipt = None;
            s.allowance_chain_ids
                .get(&item.id)
                .copied()
                .or(s.wallet_chain_id)
        }) else {
            return error(
                "Rescan allowances to confirm the chain ID before revoking.",
                cx,
            );
        };
        let is_mainnet = is_known_mainnet_chain(chain_id);
        let mut spec = RailClearSignSpec::simple(
            PrivateFundsRailId::NativeSignerDefi,
            "evm.allowance.revoke",
            format!(
                "Revoke {} allowance for {}",
                item.token_symbol, item.spender_label
            ),
            (chain_id, is_mainnet),
            token_addr,
            format!("0 {} (Revoke)", item.token_symbol),
            "Sets ERC-20 allowance strictly to 0 over Tor.",
        );
        spec.production_opted_in = true;
        spec.calldata_hex = format!("0x095ea7b3{sp:0>64}{:0>64}", "0");
        spec.token = Some((item.token_symbol.clone(), item.token_decimals));
        spec.requested_micro_usd = Some(0);
        self.stage_rail_clear_sign(
            spec,
            Some(StagedConfirmEffect::AllowanceRevoke {
                allowance_id: item.id.clone(),
            }),
            cx,
        );
    }
}
