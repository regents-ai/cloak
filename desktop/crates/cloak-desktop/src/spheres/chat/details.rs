//! Collapsible `Chat -> Details` drawer (`PRD §4.1, §7, §9, §10, §11`):
//! - Sources & folder grants (with Revoke & excluded patterns) + `ApprovalBindingV3`
//! - Preferences used (Onefold: available / included in this request / excluded)
//! - Tool chronology, Cloud Request Inspector, and honest per-turn receipts (distinct requested vs
//!   observed model, observed vs estimated vs unavailable usage, optional cloud billing)
//! - Host-backed encrypted `GateStore`, Worker Launch Contract, and Linux Guest telemetry
//! - NEVER displays hidden model reasoning.

use super::state::{ChatViewCtx, DetailsTab, inset_box, muted_xs, toggle_xsmall_btn};
use cloak_desktop_service::domains::workspace_agent::compute_context_usage_estimate;
use cloak_desktop_service::{ConversationThread, ProjectGrant, TurnReceipt, UsageKind};
use cloak_ui_kit::{
    Btn, col, format_bytes, format_usd_micros, human_plural, middle_truncate, pick, section_card,
    section_heading_xs, selectable_mono, wrap_bar,
};
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::{ActiveTheme as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

pub(crate) fn render_details_drawer(
    thread: &ConversationThread,
    grant: Option<&ProjectGrant>,
    full_width: bool,
    view_ctx: &ChatViewCtx<'_>,
    cx: &App,
) -> Stateful<Div> {
    let active_tab = view_ctx.ui.read(cx).details_tab;
    let ctx = view_ctx.ctx();
    let select = |tab: Option<DetailsTab>| {
        let ui = view_ctx.ui.clone();
        move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
            ui.update(cx, |state, cx| {
                match tab {
                    Some(tab) => state.details_tab = tab,
                    None => state.details_open = false,
                }
                cx.notify();
            });
        }
    };

    v_flex()
        .id("chat-details-drawer")
        .when(full_width, |d| d.flex_1().min_w_0())
        .when(!full_width, |d| d.w(px(310.)).flex_shrink_0().border_l_1())
        .h_full()
        .p_3()
        .gap_2()
        .border_color(cx.theme().border)
        .bg(cx.theme().secondary)
        .child(
            h_flex()
                .w_full()
                .min_w_0()
                .items_center()
                .justify_between()
                .gap_1()
                .child(section_heading_xs("Details & Evidence"))
                .child(
                    ctx.act("chat-details-close", "Close", Btn::Ghost, |ctx, _, cx| {
                        ctx.ui.update(cx, |s, cx| {
                            s.details_open = false;
                            cx.notify();
                        });
                    }),
                ),
        )
        .child(
            wrap_bar()
                .gap_1()
                .children(DetailsTab::ALL.iter().copied().map(|tab| {
                    toggle_xsmall_btn(tab.id(), tab.label(), active_tab == tab)
                        .on_click(select(Some(tab)))
                })),
        )
        .child(
            v_flex()
                .id("chat-details-scroll")
                .flex_1()
                .min_h_0()
                .gap_2()
                .overflow_y_scroll()
                .child(match active_tab {
                    DetailsTab::Summary => render_summary_tab(thread, grant, view_ctx, cx),
                    DetailsTab::Preferences => render_preferences_tab(thread, cx),
                    DetailsTab::ToolsAndCloud => render_tools_cloud_tab(thread, cx),
                    DetailsTab::StorageAndGuest => render_storage_guest_tab(view_ctx, cx),
                }),
        )
}

fn metadata_card(
    id: &'static str,
    title: &'static str,
    summary: Div,
    lines: impl IntoIterator<Item = String>,
    cx: &App,
) -> Stateful<Div> {
    section_card(id, title, None, cx)
        .child(summary)
        .children(lines.into_iter().map(|line| muted_xs(line, cx)))
}

fn render_summary_tab(
    thread: &ConversationThread,
    grant: Option<&ProjectGrant>,
    view_ctx: &ChatViewCtx<'_>,
    cx: &App,
) -> Div {
    let (status, model, route) = match &thread.locked_route {
        Some(lock) => ("Locked to", &lock.model_name, &lock.privacy_label),
        None => (
            "Unlocked ·",
            &thread.selected_model,
            &thread.selected_route_id,
        ),
    };
    let label = pick(model.trim().is_empty(), "No local model selected", model);
    let lock_text = format!("{status} {label} ({route})");
    let binding_note = thread
        .staged_patch
        .as_ref()
        .and_then(|p| p.approval_binding.as_ref())
        .map(|b| {
            format!(
                "ApprovalBindingV3 · {} · epoch {} · digest {}",
                b.operation_kind,
                b.policy_epoch,
                middle_truncate(&b.artifact_or_args_sha256, 20)
            )
        })
        .unwrap_or_else(|| "No pending write/execution approval bound.".into());

    let live_draft = view_ctx.chat_input.read(cx).value().to_string();
    let ctx_est = compute_context_usage_estimate(thread, &view_ctx.ws.local_models, &live_draft, 0);
    let eff_route = thread
        .locked_route
        .as_ref()
        .map(|l| l.route_id.as_str())
        .unwrap_or(thread.selected_route_id.as_str());
    let is_local_route = matches!(eff_route, "local" | "external_local");
    let rs = view_ctx.service.door_route_settings();
    let door = view_ctx.service.door_gateway_snapshot();
    let route_uses_tor = if is_local_route {
        false
    } else if view_ctx.sess.security_profile
        == cloak_core::security_profile::SecurityProfile::AnonCloud
        || eff_route == "zkapi"
    {
        true
    } else {
        match eff_route {
            "near" => rs.near_tor,
            "orbio_incognito" | "orbio_gateway" => rs.orbio_tor,
            "prime_inference" => rs.prime_tor,
            "pearl" => rs.pearl_tor,
            "blackthorn" => rs.blackthorn_tor,
            "gray" => rs.gray_via_tor,
            "antseed" => false,
            _ => rs.token_tor,
        }
    };
    let (network_label, network_warn) = if is_local_route {
        ("Network: On this device (no network)".to_owned(), false)
    } else if route_uses_tor {
        (
            pick(
                view_ctx.sess.tor_available,
                "Network: Tor · Provider can not see your IP",
                "Network: Tor required (Tor not running)",
            )
            .to_owned(),
            !view_ctx.sess.tor_available,
        )
    } else {
        (
            "Network: Direct HTTPS · Provider can see your IP".to_owned(),
            true,
        )
    };
    let account_label = match eff_route {
        "local" => "Account: None (on this device)".to_owned(),
        "external_local" => "Account: Local loopback server".to_owned(),
        "boundless_x402" => "Payment: Boundless Base USDC wallet (per request)".to_owned(),
        "tempo" => "Payment: Boundless Tempo USDC.e channel".to_owned(),
        "boundless_key" => "Account: Boundless API key".to_owned(),
        "zkapi" => "Payment: Unlinkable ETH ticket (no account)".to_owned(),
        "venice" => "Account: Venice key or Base USDC wallet".to_owned(),
        "surplus" => "Payment: Surplus Base USDC / API key".to_owned(),
        "antseed" => "Payment: Antseed Base USDC deposit".to_owned(),
        "opengradient_verified" => "Payment: OpenGradient Base $OPG wallet".to_owned(),
        other => format!("Account: {other} API key"),
    };
    let rewrite_label = if is_local_route {
        "Prompt rewrite: Not needed on device".to_owned()
    } else if eff_route == "boundless_x402" {
        "Prompt rewrite: Not applied on direct Boundless Base".to_owned()
    } else if door.rewrite.enabled {
        let mode_lbl = match door.rewrite.mode {
            cloak_core::FirewallRewriteMode::Review => "Review first",
            cloak_core::FirewallRewriteMode::Automatic => "Automatic",
            cloak_core::FirewallRewriteMode::Off => "Off",
        };
        format!("Prompt rewrite: {mode_lbl} ({})", door.rewrite.status_label)
    } else {
        "Prompt rewrite: Off".to_owned()
    };

    col()
        .child(metadata_card(
            "details-model-card",
            "Model & Route Lock",
            div().text_xs().child(lock_text),
            [
                format!(
                    "Mode: {} · Effort: {} · Policy epoch: {} · Run gen: {}",
                    thread.mode.label(),
                    thread.reasoning_effort.label(),
                    view_ctx.ws.active_policy_epoch,
                    thread.active_run_generation
                ),
                "Hidden model reasoning is never stored or displayed.".into(),
            ],
            cx,
        ))
        .child(
            section_card(
                "details-guarantees-card",
                "Connection & Guarantees",
                None,
                cx,
            )
            .child(
                div()
                    .text_xs()
                    .font_medium()
                    .when(network_warn, |d| d.text_color(cx.theme().warning))
                    .child(network_label),
            )
            .child(muted_xs(account_label, cx))
            .child(muted_xs(rewrite_label, cx)),
        )
        .child(metadata_card(
            "details-context-budget-card",
            "Context Budget",
            div().text_xs().font_medium().child(format!(
                "{} ({}% of window)",
                ctx_est.pill_label(),
                ctx_est.percent_used()
            )),
            [
                ctx_est.breakdown_line(),
                "Budgets space for your answer and project evidence first.".into(),
            ],
            cx,
        ))
        .child(
            section_card("details-grant-card", "Folder Grant & Permissions", None, cx).map(|c| {
                let Some(g) = grant else {
                    return c.child(muted_xs("No folder granted for this thread.", cx));
                };
                let gid = g.id.clone();
                let ctx = view_ctx.ctx();
                c.child(div().text_xs().font_medium().child(format!(
                    "{} ({})",
                    g.name,
                    pick(g.revoked, "Revoked", "Active")
                )))
                .child(muted_xs(
                    middle_truncate(&g.root_path.display().to_string(), 42),
                    cx,
                ))
                .child(muted_xs(
                    format!("Excluded: {}", g.excluded_patterns.join(", ")),
                    cx,
                ))
                .when(!g.revoked, |inner| {
                    inner.child(ctx.act(
                        "details-revoke-grant",
                        "Revoke folder access",
                        Btn::Danger,
                        move |ctx, _, cx| {
                            let _ = ctx.service.workspace_revoke_grant(&gid);
                            ctx.notify(cx);
                        },
                    ))
                })
            }),
        )
        .child(
            section_card("details-binding-card", "Exact-Effect Approval", None, cx)
                .child(div().text_xs().child(binding_note)),
        )
}

fn render_preferences_tab(thread: &ConversationThread, cx: &App) -> Div {
    let audit = &thread.preference_audit;
    col().child(
        section_card(
            "details-onefold-card",
            "Preferences used (Onefold)",
            Some(
                format!(
                    "Available: {} · Included: {} · Excluded: {} · Rev {}",
                    audit.available_count,
                    audit.included_items.len(),
                    audit.excluded_items.len(),
                    audit.preference_revision
                )
                .into(),
            ),
            cx,
        )
        .when(thread.exclude_personal_context, |el| {
            el.child(
                section_heading_xs(
                    "Isolated Work thread: Personal AI Profile & local memory are excluded.",
                )
                .text_color(cx.theme().warning),
            )
        })
        .child(section_heading_xs("Included in this request:"))
        .when(audit.included_items.is_empty(), |el| {
            el.child(muted_xs("None included for this turn.", cx))
        })
        .children(
            audit
                .included_items
                .iter()
                .map(|i| div().text_xs().child(format!("• {i}"))),
        )
        .child(section_heading_xs("Excluded:").pt_1())
        .when(audit.excluded_items.is_empty(), |el| {
            el.child(muted_xs("None excluded.", cx))
        })
        .children(
            audit
                .excluded_items
                .iter()
                .map(|i| muted_xs(format!("• {i}"), cx)),
        ),
    )
}

fn detail_entry(heading: String, cx: &App) -> Div {
    inset_box(cx)
        .p_1p5()
        .gap_0()
        .child(div().text_xs().font_medium().child(heading))
}

fn render_tools_cloud_tab(thread: &ConversationThread, cx: &App) -> Div {
    col()
        .child(
            section_card(
                "details-cloud-inspector",
                "Cloud Request Inspector",
                Some(
                    format!(
                        "Thread spend: {}",
                        format_usd_micros(thread.estimated_cost_micros)
                    )
                    .into(),
                ),
                cx,
            )
            .map(|c| {
                let Some(prev) = &thread.cloud_inspector else {
                    return c.child(muted_xs(
                        "No pending cloud folder transmission. Local turns send zero bytes.",
                        cx,
                    ));
                };
                c.child(div().text_xs().font_medium().child(format!(
                    "{} ({})",
                    prev.provider_name, prev.destination_host
                )))
                .child(muted_xs(
                    format!(
                        "Cap: {} · Est: {} · Masked secrets: {}",
                        format_usd_micros(prev.spend_cap_micros),
                        format_usd_micros(prev.estimated_cost_micros),
                        prev.masked_secret_count
                    ),
                    cx,
                ))
                .children(
                    prev.eligible_categories
                        .iter()
                        .map(|cat| div().text_xs().child(format!("Sent: {cat}"))),
                )
                .children(
                    prev.excluded_categories
                        .iter()
                        .map(|cat| muted_xs(format!("Excluded: {cat}"), cx)),
                )
            }),
        )
        .child(
            section_card(
                "details-turn-receipts",
                "Per-Turn Receipts",
                Some(human_plural(thread.turn_receipts.len(), "receipt", "receipts").into()),
                cx,
            )
            .when(thread.turn_receipts.is_empty(), |el| {
                el.child(muted_xs("No completed turns yet.", cx))
            })
            .children(thread.turn_receipts.iter().rev().take(8).map(|r| {
                let model_line = format_receipt_model_line(r);
                let usage_line = format_receipt_usage_line(r);
                let cost_line = r
                    .cost_micros
                    .map(format_usd_micros)
                    .unwrap_or_else(|| "cost unavailable".into());
                let host_suffix = r
                    .served_host
                    .as_deref()
                    .map(|h| format!(" · {h}"))
                    .unwrap_or_default();
                detail_entry(format!("{model_line} · {}", r.timestamp), cx)
                    .child(muted_xs(
                        format!(
                            "{}{host_suffix} · {usage_line} · {cost_line}",
                            r.verification_status
                        ),
                        cx,
                    ))
                    .when_some(r.near_proof.as_ref(), |el, p| {
                        let sig_line = if p.signature_verified {
                            let algo = p.signing_algo.as_deref().unwrap_or("ed25519");
                            let kind = p.signer_kind.as_deref().unwrap_or("enclave");
                            format!("Ed25519 signature verified ({algo} · {kind})")
                        } else {
                            p.signature_detail
                                .as_deref()
                                .map(|d| format!("Response signature not verified: {d}"))
                                .unwrap_or_else(|| "Response signature not verified on this turn".into())
                        };
                        el.child(muted_xs(
                            format!(
                                "Hardware: {} server(s), {} GPU(s){} · {sig_line}",
                                p.model_servers,
                                p.gpus,
                                if p.hybrid_pqc { " · PQ-TLS" } else { "" },
                            ),
                            cx,
                        ))
                        .child(selectable_mono(
                            format!("receipt-near-tls-{}", r.turn_id),
                            format!("gatewayTlsSha256: {}", middle_truncate(&p.gateway_tls_key_sha256, 40)),
                            cx,
                        ))
                        .child(selectable_mono(
                            format!("receipt-near-key-{}", r.turn_id),
                            format!("modelKey: {}", middle_truncate(&p.model_key, 40)),
                            cx,
                        ))
                        .when_some(p.signing_address.as_deref(), |el, addr| {
                            el.child(selectable_mono(
                                format!("receipt-near-signer-{}", r.turn_id),
                                format!("signingAddress: {}", middle_truncate(addr, 40)),
                                cx,
                            ))
                        })
                        .when_some(p.response_hash.as_deref(), |el, hash| {
                            el.child(selectable_mono(
                                format!("receipt-near-resp-{}", r.turn_id),
                                format!("responseHash: {}", middle_truncate(hash, 40)),
                                cx,
                            ))
                        })
                        .child(muted_xs(
                            "Proves enclave server & Ed25519 key, not model weights or host non-retention.",
                            cx,
                        ))
                    })
            })),
        )
        .child(
            section_card("details-tool-chronology", "Tool Chronology", None, cx)
                .when(thread.tool_chronology.is_empty(), |el| {
                    el.child(muted_xs("No tool events yet.", cx))
                })
                .children(thread.tool_chronology.iter().rev().take(12).map(|item| {
                    muted_xs(
                        format!("[{}] {}: {}", item.timestamp, item.kind, item.detail),
                        cx,
                    )
                })),
        )
}

fn format_receipt_model_line(r: &TurnReceipt) -> String {
    match (r.requested_model.as_deref(), r.observed_model.as_deref()) {
        (Some(req), Some(obs)) if !obs.eq_ignore_ascii_case(req) => {
            format!("Observed: {obs} (requested: {req})")
        }
        (_, Some(obs)) => format!("Observed: {obs}"),
        (Some(req), None) => format!("Requested: {req}"),
        (None, None) => r.answering_model.clone(),
    }
}

fn format_receipt_usage_line(r: &TurnReceipt) -> String {
    let (kind, prefix) = match r.usage_kind {
        UsageKind::Observed => ("Observed", ""),
        UsageKind::Estimated => ("Estimated", "~"),
        UsageKind::Unavailable => return "Usage unavailable".into(),
    };
    let tokens = |value: Option<u64>| {
        value
            .map(|n| format!("{prefix}{n}"))
            .unwrap_or_else(|| "—".into())
    };
    format!(
        "{kind} {} in / {} out",
        tokens(r.input_tokens),
        tokens(r.output_tokens)
    )
}

fn render_storage_guest_tab(view_ctx: &ChatViewCtx<'_>, cx: &App) -> Div {
    let ws = view_ctx.ws;
    let (gs, eg, wc) = (
        &ws.active_gate_store,
        &ws.execution_guest,
        &ws.worker_contract,
    );
    let storage_error = gs.last_error.as_ref().or(ws.storage_load_error.as_ref());
    let orphaned = view_ctx.service.chat_list_orphaned_recovery();
    let recovery_title = format!("Held File Recovery ({})", orphaned.len());
    let recovery_note = "Retained from deleted chats with uncertain file outcomes.";
    let empty_note = "No held file recovery records.";
    col()
        .child(
            metadata_card(
                "details-gatestore-card",
                "Encrypted Storage",
                div().text_xs().font_medium().child(gs.backing_label.clone()),
                [
                    format!(
                        "Records: {} · Seq: {} · Epoch: {} · Single writer: {}",
                        gs.record_count,
                        gs.last_seq,
                        gs.epoch,
                        pick(gs.writer_locked, "Locked", "Idle")
                    ),
                    format!(
                        "RAM: {} / {} · Disk sealed: {}",
                        format_bytes(gs.ram_bytes_used as u64),
                        format_bytes(gs.ram_cap_bytes as u64),
                        format_bytes(gs.disk_bytes_written)
                    ),
                ],
                cx,
            )
            .when_some(storage_error, |el, err| {
                el.child(
                    div()
                        .text_xs()
                        .font_medium()
                        .text_color(cx.theme().danger)
                        .child(format!("Storage error: {err}")),
                )
            }),
        )
        .child(
            section_card(
                "details-orphaned-recovery-card",
                recovery_title.clone(),
                Some(recovery_note.into()),
                cx,
            )
            .role(Role::Region)
            .accessibility_id("details-orphaned-recovery-card")
            .aria_label(format!("{recovery_title}. {recovery_note}"))
            .when(orphaned.is_empty(), |el| {
                el.child(
                    div()
                        .id("details-orphaned-recovery-empty")
                        .role(Role::Label)
                        .aria_label(empty_note)
                        .child(muted_xs(empty_note, cx)),
                )
            })
            .children(orphaned.into_iter().enumerate().map(|(ix, rec)| {
                let heading = format!(
                    "{} · {} ({})",
                    rec.operation_id,
                    human_plural(rec.file_count, "file", "files"),
                    if rec.undo { "undo" } else { "apply" }
                );
                let ax_summary = format!("{heading}. Thread: {}. {}", rec.thread_id, rec.summary);
                detail_entry(heading, cx)
                    .id(("details-orphaned-recovery-row", ix))
                    .role(Role::Group)
                    .aria_label(ax_summary)
                    .gap_0p5()
                    .child(muted_xs(format!("Thread: {}", rec.thread_id), cx))
                    .child(muted_xs(rec.summary, cx))
            })),
        )
        .child(metadata_card(
            "details-worker-card",
            "Nanocode Worker Contract",
            div().text_xs().child(format!(
                "Profile: {} · Alias: {} -> {}",
                wc.profile.as_str(),
                wc.model_alias.session_alias,
                middle_truncate(&wc.model_alias.real_model_id, 28)
            )),
            [format!(
                "without_defaults={} · direct_net={} · subtask_depth={} · tools={}",
                wc.tools_without_defaults,
                wc.direct_network,
                wc.max_subtask_depth,
                wc.allowed_tools.len()
            )],
            cx,
        ))
        .child(metadata_card(
            "details-guest-card",
            "Execution-Only Linux Guest",
            div().text_xs().font_medium().child(eg.backend.display_name),
            [
                format!(
                    "3-OS backends: {} · Helper: {} · Initramfs: {}",
                    eg.all_backends_count, eg.backend.helper_binary, eg.backend.initramfs_asset
                ),
                format!(
                    "Pack verified: {} · NIC: off · Host shell fallback: never · Destroyed runs: {}",
                    eg.pack.signature_verified, eg.destroyed_sessions_count
                ),
                format!(
                    "Sealed VM floors preserved: {} MiB boot / {} MiB idle (Win {} MiB min)",
                    eg.sealed_vm_boot_floor_mib,
                    eg.sealed_vm_idle_floor_mib,
                    eg.windows_min_dynamic_mib
                ),
            ],
            cx,
        ))
}
