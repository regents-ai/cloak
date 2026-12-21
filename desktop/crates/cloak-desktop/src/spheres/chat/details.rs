//! Collapsible `Chat -> Details` drawer (`PRD §4.1, §7, §9, §10, §11`):
//! - Sources & folder grants (with Revoke & excluded patterns) + `ApprovalBindingV3`
//! - Preferences used (Onefold: available / included in this request / excluded)
//! - Tool chronology, Cloud Request Inspector, and honest per-turn receipts (distinct requested vs
//!   observed model, observed vs estimated vs unavailable usage, optional cloud billing)
//! - Host-backed encrypted `GateStore`, Worker Launch Contract, and Linux Guest telemetry
//! - NEVER displays hidden model reasoning.

use super::state::{ChatViewCtx, DetailsTab, inset_box};
use cloak_desktop_service::domains::workspace_agent::compute_context_usage_estimate;
use cloak_desktop_service::{ConversationThread, ProjectGrant, TurnReceipt, UsageKind};
use cloak_ui_kit::{Btn, Format, NoticeTone, StatusPill, ThemeTokens, UiSurface};
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::ActiveTheme as _;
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

    let ui_close = view_ctx.ui.clone();
    let tabs_bar = UiSurface::bar().gap_1().children(
        DetailsTab::ALL
            .iter()
            .copied()
            .map(|tab| Btn::choice(tab.id(), tab.label(), active_tab == tab, select(Some(tab)))),
    );
    let tab_body: AnyElement = match active_tab {
        DetailsTab::Summary => render_summary_tab(thread, grant, view_ctx, cx).into_any_element(),
        DetailsTab::Preferences => render_preferences_tab(thread, cx).into_any_element(),
        DetailsTab::ToolsAndCloud => render_tools_cloud_tab(thread, cx).into_any_element(),
        DetailsTab::StorageAndGuest => render_storage_guest_tab(view_ctx, cx).into_any_element(),
    };
    cloak_ui_kit::InspectorDrawer::new("chat-details-drawer", "Details & Evidence")
        .width(310.0)
        .full_width(full_width)
        .on_close("chat-details-close", move |_, _, cx| {
            ui_close.update(cx, |s, cx| {
                s.details_open = false;
                cx.notify();
            });
        })
        .sub_bar(tabs_bar)
        .child(tab_body)
        .render(cx)
}

fn metadata_card(
    id: &'static str,
    title: &'static str,
    summary: Div,
    lines: impl IntoIterator<Item = String>,
    cx: &App,
) -> Stateful<Div> {
    UiSurface::titled_card(id, title, None, None, cx)
        .child(summary)
        .children(
            lines
                .into_iter()
                .map(|line| UiSurface::quiet(line, cx).font_features(ThemeTokens::tabular_nums())),
        )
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
    let label = Format::pick(model.trim().is_empty(), "No local model selected", model);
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
                Format::middle_truncate(&b.artifact_or_args_sha256, 20)
            )
        })
        .unwrap_or_else(|| "No pending write/execution approval bound.".into());

    let live_draft = view_ctx.chat_input.read(cx).value().to_string();
    let ctx_est = compute_context_usage_estimate(thread, &view_ctx.ws.local_models, &live_draft, 0);

    UiSurface::col()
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
        .child(metadata_card(
            "details-context-budget-card",
            "Context Budget",
            div()
                .text_xs()
                .font_medium()
                .font_features(ThemeTokens::tabular_nums())
                .child(format!(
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
            UiSurface::titled_card(
                "details-grant-card",
                "Folder Grant & Permissions",
                None,
                None,
                cx,
            )
            .map(|c| {
                let Some(g) = grant else {
                    return c.child(UiSurface::quiet("No folder granted for this thread.", cx));
                };
                let gid = g.id.clone();
                let ctx = view_ctx.ctx();
                c.child(
                    UiSurface::bar()
                        .justify_between()
                        .child(div().text_xs().font_medium().child(g.name.clone()))
                        .child(StatusPill::label(
                            Format::pick(g.revoked, "Revoked", "Active"),
                            if g.revoked {
                                NoticeTone::Neutral
                            } else {
                                NoticeTone::LiveGreen
                            },
                            cx,
                        )),
                )
                .child(UiSurface::quiet(
                    Format::middle_truncate(&g.root_path.display().to_string(), 42),
                    cx,
                ))
                .child(UiSurface::quiet(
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
            UiSurface::titled_card(
                "details-binding-card",
                "Exact-Effect Approval",
                None,
                None,
                cx,
            )
            .child(div().text_xs().child(binding_note)),
        )
}

fn render_preferences_tab(thread: &ConversationThread, cx: &App) -> Div {
    let audit = &thread.preference_audit;
    UiSurface::col().child(
        UiSurface::titled_card(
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
            None,
            cx,
        )
        .when(thread.exclude_personal_context, |el| {
            el.child(
                UiSurface::heading_xs(
                    "Isolated Work thread: Personal AI Profile & local memory are excluded.",
                )
                .text_color(cx.theme().warning),
            )
        })
        .child(UiSurface::heading_xs("Included in this request:"))
        .when(audit.included_items.is_empty(), |el| {
            el.child(UiSurface::quiet("None included for this turn.", cx))
        })
        .children(
            audit
                .included_items
                .iter()
                .map(|i| div().text_xs().child(format!("• {i}"))),
        )
        .child(UiSurface::heading_xs("Excluded:").pt_1())
        .when(audit.excluded_items.is_empty(), |el| {
            el.child(UiSurface::quiet("None excluded.", cx))
        })
        .children(
            audit
                .excluded_items
                .iter()
                .map(|i| UiSurface::quiet(format!("• {i}"), cx)),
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
    UiSurface::col()
        .child(
            UiSurface::titled_card(
                "details-cloud-inspector",
                "Cloud Request Inspector",
                Some(
                    format!(
                        "Thread spend: {}",
                        Format::usd_micros(thread.estimated_cost_micros)
                    )
                    .into(),
                ),
                None,
                cx,
            )
            .map(|c| {
                let Some(prev) = &thread.cloud_inspector else {
                    return c.child(UiSurface::quiet(
                        "No pending cloud folder transmission. Local turns send zero bytes.",
                        cx,
                    ));
                };
                c.child(div().text_xs().font_medium().child(format!(
                    "{} ({})",
                    prev.provider_name, prev.destination_host
                )))
                .child(
                    UiSurface::quiet(
                        format!(
                            "Cap: {} · Est: {} · Masked secrets: {}",
                            Format::usd_micros(prev.spend_cap_micros),
                            Format::usd_micros(prev.estimated_cost_micros),
                            prev.masked_secret_count
                        ),
                        cx,
                    )
                    .font_features(ThemeTokens::tabular_nums()),
                )
                .children(
                    prev.eligible_categories
                        .iter()
                        .map(|cat| div().text_xs().child(format!("Sent: {cat}"))),
                )
                .children(
                    prev.excluded_categories
                        .iter()
                        .map(|cat| UiSurface::quiet(format!("Excluded: {cat}"), cx)),
                )
            }),
        )
        .child(
            UiSurface::titled_card(
                "details-turn-receipts",
                "Per-Turn Receipts",
                Some(Format::plural(thread.turn_receipts.len(), "receipt", "receipts").into()),
                None,
                cx,
            )
            .when(thread.turn_receipts.is_empty(), |el| {
                el.child(UiSurface::quiet("No completed turns yet.", cx))
            })
            .children(thread.turn_receipts.iter().rev().take(8).map(|r| {
                let model_line = format_receipt_model_line(r);
                let usage_line = format_receipt_usage_line(r);
                let cost_line = r
                    .cost_micros
                    .map(Format::usd_micros)
                    .unwrap_or_else(|| "cost unavailable".into());
                let host_suffix = r
                    .served_host
                    .as_deref()
                    .map(|h| format!(" · {h}"))
                    .unwrap_or_default();
                detail_entry(format!("{model_line} · {}", r.timestamp), cx).child(
                    UiSurface::quiet(
                        format!(
                            "{}{host_suffix} · {usage_line} · {cost_line}",
                            r.verification_status
                        ),
                        cx,
                    )
                    .font_features(ThemeTokens::tabular_nums()),
                )
            })),
        )
        .child(
            UiSurface::titled_card("details-tool-chronology", "Tool Chronology", None, None, cx)
                .when(thread.tool_chronology.is_empty(), |el| {
                    el.child(UiSurface::quiet("No tool events yet.", cx))
                })
                .children(thread.tool_chronology.iter().rev().take(12).map(|item| {
                    UiSurface::quiet(
                        format!("[{}] {}: {}", item.timestamp, item.kind, item.detail),
                        cx,
                    )
                    .font_features(ThemeTokens::tabular_nums())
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
    UiSurface::col()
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
                        Format::pick(gs.writer_locked, "Locked", "Idle")
                    ),
                    format!(
                        "RAM: {} / {} · Disk sealed: {}",
                        Format::bytes(gs.ram_bytes_used as u64),
                        Format::bytes(gs.ram_cap_bytes as u64),
                        Format::bytes(gs.disk_bytes_written)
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
            UiSurface::titled_card("details-orphaned-recovery-card", recovery_title.clone(), Some(recovery_note.into()), None, cx)
            .role(Role::Region)
            .accessibility_id("details-orphaned-recovery-card")
            .aria_label(format!("{recovery_title}. {recovery_note}"))
            .when(orphaned.is_empty(), |el| {
                el.child(
                    div()
                        .id("details-orphaned-recovery-empty")
                        .role(Role::Label)
                        .aria_label(empty_note)
                        .child(UiSurface::quiet(empty_note, cx)),
                )
            })
            .children(orphaned.into_iter().enumerate().map(|(ix, rec)| {
                let heading = format!(
                    "{} · {} ({})",
                    rec.operation_id,
                    Format::plural(rec.file_count, "file", "files"),
                    if rec.undo { "undo" } else { "apply" }
                );
                let ax_summary = format!("{heading}. Thread: {}. {}", rec.thread_id, rec.summary);
                detail_entry(heading, cx)
                    .id(("details-orphaned-recovery-row", ix))
                    .role(Role::Group)
                    .aria_label(ax_summary)
                    .gap_0p5()
                    .child(UiSurface::quiet(format!("Thread: {}", rec.thread_id), cx))
                    .child(UiSurface::quiet(rec.summary, cx))
            })),
        )
        .child(metadata_card(
            "details-worker-card",
            "Nanocode Worker Contract",
            div().text_xs().child(format!(
                "Profile: {} · Alias: {} -> {}",
                wc.profile.as_str(),
                wc.model_alias.session_alias,
                Format::middle_truncate(&wc.model_alias.real_model_id, 28)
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
