//! Collapsible `Chat -> Details` drawer (`PRD §4.1, §7, §9, §10, §11`):
//! - Sources & folder grants (with Revoke & excluded patterns) + `ApprovalBindingV3`
//! - Onefold preferences selected or excluded for the request
//! - Tool chronology, Cloud Request Inspector, and honest per-turn receipts (distinct requested vs
//!   observed model, observed vs estimated vs unavailable usage, optional cloud billing)
//! - Host-backed encrypted `GateStore`, Worker Launch Contract, and Linux Guest telemetry
//! - NEVER displays hidden model reasoning.

use super::state::{ChatViewCtx, DetailsTab, muted_xs, toggle_xsmall_btn};
use cloak_desktop_service::{
    ConversationThread, ProjectGrant, TurnPreferenceAudit, TurnReceipt, UsageKind,
};
use cloak_ui_kit::{
    col, format_bytes, format_usd_micros, human_plural, middle_truncate, pick, section_card,
    section_heading_xs,
};
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::{
    ActiveTheme as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex, v_flex,
};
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
                .justify_between()
                .gap_1()
                .child(section_heading_xs("Details & Evidence"))
                .child(
                    Button::new("chat-details-close")
                        .xsmall()
                        .ghost()
                        .label("Close")
                        .on_click(select(None)),
                ),
        )
        .child(
            h_flex()
                .w_full()
                .gap_1()
                .flex_wrap()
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

    col()
        .child(metadata_card(
            "details-model-card",
            "Model & Route Lock",
            div().text_xs().child(lock_text),
            [
                format!(
                    "Mode: {} · Policy epoch: {} · Run gen: {}",
                    thread.mode.label(),
                    view_ctx.ws.active_policy_epoch,
                    thread.active_run_generation
                ),
                "Hidden model reasoning is never stored or displayed.".into(),
            ],
            cx,
        ))
        .child(
            section_card("details-grant-card", "Folder Grant & Permissions", None, cx).map(|c| {
                let Some(g) = grant else {
                    return c.child(muted_xs("No folder granted for this thread.", cx));
                };
                let gid = g.id.clone();
                let svc = view_ctx.service.clone();
                let par = view_ctx.parent.clone();
                c.child(div().text_xs().font_medium().child(format!(
                    "{} ({})",
                    g.name,
                    if g.revoked { "Revoked" } else { "Active" }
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
                    inner.child(
                        Button::new("details-revoke-grant")
                            .xsmall()
                            .danger()
                            .label("Revoke folder access")
                            .on_click(move |_, _, cx| {
                                let _ = svc.workspace_revoke_grant(&gid);
                                par.update(cx, |_, cx| cx.notify());
                            }),
                    )
                })
            }),
        )
        .child(
            section_card("details-binding-card", "Exact-Effect Approval", None, cx)
                .child(div().text_xs().child(binding_note)),
        )
}

fn recent_receipts(thread: &ConversationThread) -> impl Iterator<Item = &TurnReceipt> {
    thread.turn_receipts.iter().rev().take(8)
}

fn render_preferences_tab(thread: &ConversationThread, cx: &App) -> Div {
    let audit = &thread.preference_audit;
    let revision = (audit.preference_revision > 0)
        .then(|| format!("Profile revision {}", audit.preference_revision).into());
    col().child(
        section_card("details-onefold-card", "Onefold preferences", revision, cx)
            .when(thread.exclude_personal_context, |el| {
                el.child(
                    section_heading_xs("Isolated work excludes your AI Profile and local memory.")
                        .text_color(cx.theme().warning),
                )
            })
            .child(section_heading_xs("Selected for the last request"))
            .when(audit.included_items.is_empty(), |el| {
                let note = if *audit == TurnPreferenceAudit::default()
                    && recent_receipts(thread).any(|r| r.onefold.is_some())
                {
                    "Selection details aren’t saved. See Tools & Cloud for recent Onefold receipts."
                } else {
                    "No selection recorded."
                };
                el.child(muted_xs(note, cx))
            })
            .children(
                audit
                    .included_items
                    .iter()
                    .map(|i| div().text_xs().child(format!("• {i}"))),
            )
            .child(section_heading_xs("Excluded").pt_1())
            .when(audit.excluded_items.is_empty(), |el| {
                el.child(muted_xs("No exclusions recorded.", cx))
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
    v_flex()
        .w_full()
        .min_w_0()
        .p_1p5()
        .rounded_sm()
        .bg(cx.theme().background)
        .border_1()
        .border_color(cx.theme().border)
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
            .children(recent_receipts(thread).map(|r| {
                let model_line = format_receipt_model_line(r);
                let usage_line = format_receipt_usage_line(r);
                let cost_line = r
                    .cost_micros
                    .map(format_usd_micros)
                    .unwrap_or_else(|| "cost unavailable".into());
                let host_suffix = r
                    .served_host
                    .as_deref()
                    .filter(|h| !r.verification_status.contains(h))
                    .map(|h| format!(" · {h}"))
                    .unwrap_or_default();
                detail_entry(format!("{model_line} · {}", r.timestamp), cx)
                    .when_some(r.onefold, |el, delivery| {
                        let items = human_plural(delivery.count, "preference", "preferences");
                        el.child(muted_xs(
                            format!(
                                "Onefold sent {items} to the local model · revision {}",
                                delivery.revision
                            ),
                            cx,
                        ))
                    })
                    .child(muted_xs(
                        format!(
                            "{}{host_suffix} · {usage_line} · {cost_line}",
                            r.verification_status
                        ),
                        cx,
                    ))
            })),
        )
        .child(
            section_card("details-tool-chronology", "Tool Chronology", None, cx)
                .when(thread.tool_chronology.is_empty(), |el| {
                    el.child(muted_xs("No tool events yet.", cx))
                })
                .children(thread.tool_chronology.iter().rev().take(12).map(|item| {
                    let detail = if item.kind == "storage_error" {
                        super::saved_work::storage_guidance(&item.detail)
                    } else {
                        &item.detail
                    };
                    muted_xs(format!("[{}] {}: {detail}", item.timestamp, item.kind), cx)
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
                        .child(super::saved_work::storage_guidance(err)),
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
