//! Collapsible `Chat -> Details` drawer (`PRD §4.1, §7, §9, §10, §11`). Never shows hidden reasoning.

use super::ChatViewCtx;
use super::state::{DetailsTab, inset_box};
use cloak_core::security_profile::SecurityProfile;
use cloak_desktop_service::domains::workspace_agent::compute_context_usage_estimate;
use cloak_desktop_service::{ConversationThread, ProjectGrant, TurnReceipt, UsageKind};
use cloak_ui_kit::{
    Btn, FormPageBuilder, Format, InspectorDrawer, NoticeTone, Row, SectionTabs, StatusPill,
    ThemeTokens, UiSurface,
};
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::*;

pub(crate) fn render_details_drawer(
    t: &ConversationThread,
    g: Option<&ProjectGrant>,
    full_width: bool,
    vc: &ChatViewCtx<'_>,
    cx: &App,
) -> Stateful<Div> {
    let tab = vc.ui.read(cx).details_tab;
    let ui_t = vc.ui.clone();
    let ui_c = vc.ui.clone();
    let tabs = SectionTabs::choices(
        "chat-details-tab",
        DetailsTab::ALL,
        tab,
        move |next, _, cx| {
            ui_t.update(cx, |s, cx| {
                s.details_tab = next;
                cx.notify();
            });
        },
    );
    let body = match tab {
        DetailsTab::Summary => summary_tab(t, g, vc, cx),
        DetailsTab::Preferences => prefs_tab(t, cx),
        DetailsTab::ToolsAndCloud => tools_cloud_tab(t, cx),
        DetailsTab::StorageAndGuest => storage_guest_tab(vc, cx),
    };
    InspectorDrawer::new("chat-details-drawer", "Details & Evidence")
        .width(310.0)
        .full_width(full_width)
        .on_close("chat-details-close", move |_, _, cx| {
            ui_c.update(cx, |s, cx| {
                s.details_open = false;
                cx.notify();
            })
        })
        .sub_bar(tabs)
        .child(body)
        .render(cx)
}

fn entry(heading: String, cx: &App) -> Div {
    inset_box(cx)
        .p_1p5()
        .gap_0()
        .child(div().text_xs().font_medium().child(heading))
}

fn route_guarantees(eff: &str, vc: &ChatViewCtx<'_>) -> ((String, bool), String, String) {
    let local = matches!(eff, "local" | "external_local");
    let rs = vc.service.door_route_settings();
    let door = vc.service.door_gateway_snapshot();
    let tor = !local
        && (vc.sess.security_profile == SecurityProfile::AnonCloud
            || eff == "zkapi"
            || match eff {
                "near" => rs.near_tor,
                "orbio_incognito" | "orbio_gateway" => rs.orbio_tor,
                "prime_inference" => rs.prime_tor,
                "pearl" => rs.pearl_tor,
                "blackthorn" => rs.blackthorn_tor,
                "gray" => rs.gray_via_tor,
                "antseed" => false,
                _ => rs.token_tor,
            });
    let net = if eff == "external_local" {
        (
            "Network: Loopback server · May forward requests".into(),
            true,
        )
    } else if local {
        ("Network: On this device (no network)".into(), false)
    } else if tor {
        (
            Format::pick(
                vc.sess.tor_available,
                "Network: Tor · Provider can not see your IP",
                "Network: Tor required (Tor not running)",
            )
            .into(),
            !vc.sess.tor_available,
        )
    } else {
        (
            "Network: Direct HTTPS · Provider can see your IP".into(),
            true,
        )
    };
    let acct = match eff {
        "local" => "Account: None (on this device)".into(),
        "external_local" => "Account: Local loopback server".into(),
        "boundless_x402" => "Payment: Boundless Base USDC wallet (per request)".into(),
        "tempo" => "Payment: Boundless Tempo USDC.e channel".into(),
        "boundless_key" => "Account: Boundless API key".into(),
        "zkapi" => "Payment: Unlinkable ETH ticket (no account)".into(),
        "venice" => "Account: Venice key or Base USDC wallet".into(),
        "surplus" => "Payment: Surplus Base USDC / API key".into(),
        "antseed" => "Payment: Antseed Base USDC deposit".into(),
        "opengradient_verified" => "Payment: OpenGradient Base $OPG wallet".into(),
        "fluence" => "Account: Fluence API key (provider-enforced ZDR)".into(),
        "offrouter" => "Account: OffRouter prepaid key (gateway sees content)".into(),
        o => format!("Account: {o} API key"),
    };
    let rw = if eff == "external_local" {
        "Prompt rewrite: Off".into()
    } else if local {
        "Prompt rewrite: Not needed on device".into()
    } else if eff == "boundless_x402" {
        "Prompt rewrite: Not applied on direct Boundless Base".into()
    } else if door.rewrite.enabled {
        let m = match door.rewrite.mode {
            cloak_core::FirewallRewriteMode::Review => "Review first",
            cloak_core::FirewallRewriteMode::Automatic => "Automatic",
            cloak_core::FirewallRewriteMode::Off => "Off",
        };
        format!("Prompt rewrite: {m} ({})", door.rewrite.status_label)
    } else {
        "Prompt rewrite: Off".into()
    };
    (net, acct, rw)
}

fn summary_tab(
    t: &ConversationThread,
    grant: Option<&ProjectGrant>,
    vc: &ChatViewCtx<'_>,
    cx: &App,
) -> Stateful<Div> {
    let st = Format::pick(t.locked_route.is_some(), "Locked to", "Selected");
    let route = super::route_by_id(vc.route).privacy_label;
    let lock = format!(
        "{st} {} ({route})",
        Format::pick(vc.model.is_empty(), "No model selected", &vc.model)
    );
    let meta = format!(
        "Mode: {} · Effort: {} · Policy epoch: {} · Run gen: {}\nHidden model reasoning is never stored or displayed.",
        t.mode.label(),
        t.reasoning_effort.label(),
        vc.ws.active_policy_epoch,
        t.active_run_generation
    );
    let est =
        compute_context_usage_estimate(t, &vc.ws.local_models, &vc.chat_input.read(cx).value(), 0);
    let ((net, warn), acct, rw) = route_guarantees(vc.route, vc);
    let status = match vc.route {
        "external_local" => "Server",
        _ if warn => "Direct/Warn",
        _ => "Protected",
    };
    let bind = t
        .staged_patch
        .as_ref()
        .and_then(|p| p.approval_binding.as_ref())
        .map_or_else(
            || "No pending write/execution approval bound.".into(),
            |b| {
                format!(
                    "ApprovalBindingV3 · {} · epoch {} · digest {}",
                    b.operation_kind,
                    b.policy_epoch,
                    Format::middle_truncate(&b.artifact_or_args_sha256, 20)
                )
            },
        );
    let mut b = FormPageBuilder::new("details-summary")
        .gap(10.)
        .section("details-model-card", "Model & Route Lock", cx)
        .kv(lock, meta, "", cx)
        .section("details-guarantees-card", "Connection & Guarantees", cx)
        .row(
            Row::new(net)
                .subtitle(format!("{acct}\n{rw}"))
                .status(
                    status,
                    if warn {
                        NoticeTone::SecurityOrange
                    } else {
                        NoticeTone::LiveGreen
                    },
                    cx,
                )
                .render(cx),
        )
        .section("details-context-budget-card", "Context Budget", cx)
        .kv(
            format!("{} ({}% of window)", est.pill_label(), est.percent_used()),
            format!(
                "{}\nBudgets space for your answer and project evidence first.",
                est.breakdown_line()
            ),
            "",
            cx,
        )
        .section("details-grant-card", "Folder Grant & Permissions", cx)
        .empty_fallback("No folder granted for this thread.");
    if let Some(g) = grant {
        let gid = g.id.clone();
        let ctx = vc.ctx();
        let tone = if g.revoked {
            NoticeTone::Neutral
        } else {
            NoticeTone::LiveGreen
        };
        let sub = format!(
            "{}\nExcluded: {}",
            Format::middle_truncate(&g.root_path.display().to_string(), 42),
            g.excluded_patterns.join(", ")
        );
        let pill = StatusPill::label(Format::pick(g.revoked, "Revoked", "Active"), tone, cx);
        b = b.sub(g.name.clone(), sub, pill, cx);
        if !g.revoked {
            b = b.child(div().px_3().pb_2().child(ctx.svc_act(
                "details-revoke-grant",
                "Revoke folder access",
                Btn::Danger,
                move |s| s.workspace_revoke_grant(&gid),
            )));
        }
    }
    b.section("details-binding-card", "Exact-Effect Approval", cx)
        .kv(bind, "", "", cx)
        .finish(cx)
}

fn prefs_tab(t: &ConversationThread, cx: &App) -> Stateful<Div> {
    let a = &t.preference_audit;
    let sub = format!(
        "Available: {} · Included: {} · Excluded: {} · Rev {}",
        a.available_count,
        a.included_items.len(),
        a.excluded_items.len(),
        a.preference_revision
    );
    let mut b = FormPageBuilder::new("details-prefs").gap(10.).section_sub(
        "details-onefold-card",
        "Preferences used (Onefold)",
        sub,
        cx,
    );
    if t.exclude_personal_context {
        b = b.banner(
            NoticeTone::SecurityOrange,
            "Personal profile and local memory are excluded.",
            None,
            cx,
        );
    }
    let inc = if a.included_items.is_empty() {
        "None included for this turn.".into()
    } else {
        a.included_items
            .iter()
            .map(|i| format!("• {i}"))
            .collect::<Vec<_>>()
            .join("\n")
    };
    let exc = if a.excluded_items.is_empty() {
        "None excluded.".into()
    } else {
        a.excluded_items
            .iter()
            .map(|i| format!("• {i}"))
            .collect::<Vec<_>>()
            .join("\n")
    };
    b.kv("Included in this request", inc, "", cx)
        .kv("Excluded", exc, "", cx)
        .finish(cx)
}

fn near_proof_rows(r: &TurnReceipt, cx: &App) -> Vec<AnyElement> {
    let Some(p) = &r.near_proof else {
        return Vec::new();
    };
    let sig = if p.signature_verified {
        format!(
            "Ed25519 signature verified ({} · {})",
            p.signing_algo.as_deref().unwrap_or("ed25519"),
            p.signer_kind.as_deref().unwrap_or("enclave")
        )
    } else {
        p.signature_detail.as_deref().map_or_else(
            || "Response signature not verified on this turn".into(),
            |d| format!("Response signature not verified: {d}"),
        )
    };
    let mut summary_parts = Vec::new();
    if p.model_servers > 0 || p.gpus > 0 {
        summary_parts.push(format!(
            "Hardware: {} server(s), {} GPU(s){}",
            p.model_servers,
            p.gpus,
            Format::pick(p.hybrid_pqc, " · PQ-TLS", "")
        ));
    } else if p.hybrid_pqc {
        summary_parts.push("PQ-TLS".into());
    }
    summary_parts.push(sig);
    let fields = [
        (
            "tls",
            "gatewayTlsSha256",
            (!p.gateway_tls_key_sha256.trim().is_empty())
                .then_some(p.gateway_tls_key_sha256.as_str()),
        ),
        (
            "key",
            "modelKey",
            (!p.model_key.trim().is_empty()).then_some(p.model_key.as_str()),
        ),
        (
            "signer",
            "signingAddress",
            p.signing_address
                .as_deref()
                .filter(|s| !s.trim().is_empty()),
        ),
        (
            "req",
            "requestHash",
            p.request_hash.as_deref().filter(|s| !s.trim().is_empty()),
        ),
        (
            "resp",
            "responseHash",
            p.response_hash.as_deref().filter(|s| !s.trim().is_empty()),
        ),
    ];
    let mut out = vec![UiSurface::quiet(summary_parts.join(" · "), cx).into_any_element()];
    for (k, l, val) in fields {
        if let Some(v) = val {
            out.push(
                UiSurface::selectable_mono(
                    format!("receipt-near-{k}-{}", r.turn_id),
                    format!("{l}: {}", Format::middle_truncate(v, 40)),
                    cx,
                )
                .into_any_element(),
            );
        }
    }
    out.push(
        UiSurface::quiet(
            "Proves enclave server & Ed25519 key, not model weights or host non-retention.",
            cx,
        )
        .into_any_element(),
    );
    out
}

fn tools_cloud_tab(t: &ConversationThread, cx: &App) -> Stateful<Div> {
    let tnum = ThemeTokens::tabular_nums();
    let mut b = FormPageBuilder::new("details-tools-cloud")
        .gap(10.)
        .section_sub(
            "details-cloud-inspector",
            "Cloud Request Inspector",
            format!(
                "Thread spend: {}",
                Format::usd_micros(t.estimated_cost_micros)
            ),
            cx,
        )
        .empty_fallback("No pending cloud folder transmission. Local turns send zero bytes.");
    if let Some(p) = &t.cloud_inspector {
        let cap = format!(
            "Cap: {} · Est: {} · Masked secrets: {}",
            Format::usd_micros(p.spend_cap_micros),
            Format::usd_micros(p.estimated_cost_micros),
            p.masked_secret_count
        );
        b = b
            .kv(
                format!("{} ({})", p.provider_name, p.destination_host),
                cap,
                "",
                cx,
            )
            .rows(
                p.eligible_categories
                    .iter()
                    .map(|s| Row::kv_sub(format!("Sent: {s}"), "", "", cx)),
            )
            .rows(
                p.excluded_categories
                    .iter()
                    .map(|s| Row::kv_sub(format!("Excluded: {s}"), "", "", cx)),
            );
    }
    let rec_rows = t.turn_receipts.iter().rev().take(32).map(|r| {
        let cost = super::receipt_evidence::format_receipt_cost_badge(r)
            .map(|(c, _)| c)
            .unwrap_or_else(|| "cost unavailable".into());
        let host = r
            .served_host
            .as_deref()
            .map_or_else(String::new, |h| format!(" · {h}"));
        let line = format!(
            "{}{host} · {} · {cost}",
            r.verification_status,
            receipt_usage(r)
        );
        entry(format!("{} · {}", receipt_model(r), r.timestamp), cx)
            .child(UiSurface::quiet(line, cx).font_features(tnum.clone()))
            .children(near_proof_rows(r, cx))
            .into_any_element()
    });
    let tool_rows = t.tool_chronology.iter().rev().take(12).map(|i| {
        UiSurface::quiet(format!("[{}] {}: {}", i.timestamp, i.kind, i.detail), cx)
            .px_3()
            .py_1()
            .font_features(tnum.clone())
            .into_any_element()
    });
    b.section_sub(
        "details-turn-receipts",
        "Per-Turn Receipts",
        Format::plural(t.turn_receipts.len(), "receipt", "receipts"),
        cx,
    )
    .empty_fallback("No completed turns yet.")
    .rows(rec_rows)
    .section("details-tool-chronology", "Tool Chronology", cx)
    .empty_fallback("No tool events yet.")
    .rows(tool_rows)
    .finish(cx)
}

fn receipt_model(r: &TurnReceipt) -> String {
    match (r.requested_model.as_deref(), r.observed_model.as_deref()) {
        (Some(req), Some(obs)) if !obs.eq_ignore_ascii_case(req) => {
            format!("Observed: {obs} (requested: {req})")
        }
        (_, Some(obs)) => format!("Observed: {obs}"),
        (Some(req), None) => format!("Requested: {req}"),
        (None, None) => r.answering_model.clone(),
    }
}

fn receipt_usage(r: &TurnReceipt) -> String {
    let (kind, pfx) = match r.usage_kind {
        UsageKind::Observed => ("Observed", ""),
        UsageKind::Estimated => ("Estimated", "~"),
        UsageKind::Unavailable => return "Usage unavailable".into(),
    };
    let tok = |v: Option<u64>| v.map_or_else(|| "—".into(), |n| format!("{pfx}{n}"));
    format!(
        "{kind} {} in / {} out",
        tok(r.input_tokens),
        tok(r.output_tokens)
    )
}

fn storage_guest_tab(vc: &ChatViewCtx<'_>, cx: &App) -> Stateful<Div> {
    let (gs, eg, wc) = (
        &vc.ws.active_gate_store,
        &vc.ws.execution_guest,
        &vc.ws.worker_contract,
    );
    let err = gs.last_error.as_ref().or(vc.ws.storage_load_error.as_ref());
    let orphaned = vc.service.chat_list_orphaned_recovery();
    let rec_title = format!("Held File Recovery ({})", orphaned.len());
    let rec_note = "Retained from deleted chats with uncertain file outcomes.";
    let empty_note = "No held file recovery records.";
    let gs_sub = format!(
        "Records: {} · Seq: {} · Epoch: {} · Single writer: {}\nRAM: {} / {} · Disk sealed: {}",
        gs.record_count,
        gs.last_seq,
        gs.epoch,
        Format::pick(gs.writer_locked, "Locked", "Idle"),
        Format::bytes(gs.ram_bytes_used as u64),
        Format::bytes(gs.ram_cap_bytes as u64),
        Format::bytes(gs.disk_bytes_written),
    );
    let mut rec_card = UiSurface::titled_card(
        "details-orphaned-recovery-card",
        rec_title.clone(),
        Some(rec_note.into()),
        None,
        cx,
    )
    .role(Role::Region)
    .accessibility_id("details-orphaned-recovery-card")
    .aria_label(format!("{rec_title}. {rec_note}"));
    rec_card = if orphaned.is_empty() {
        rec_card.child(
            div()
                .id("details-orphaned-recovery-empty")
                .role(Role::Label)
                .aria_label(empty_note)
                .child(UiSurface::quiet(empty_note, cx)),
        )
    } else {
        rec_card.children(orphaned.into_iter().enumerate().map(|(ix, r)| {
            let head = format!(
                "{} · {} ({})",
                r.operation_id,
                Format::plural(r.file_count, "file", "files"),
                Format::pick(r.undo, "undo", "apply")
            );
            let ax = format!("{head}. Thread: {}. {}", r.thread_id, r.summary);
            entry(head, cx)
                .id(("details-orphaned-recovery-row", ix))
                .role(Role::Group)
                .aria_label(ax)
                .gap_0p5()
                .child(UiSurface::quiet(format!("Thread: {}", r.thread_id), cx))
                .child(UiSurface::quiet(r.summary, cx))
        }))
    };
    let wc_head = format!(
        "Profile: {} · Alias: {} -> {}",
        wc.profile.as_str(),
        wc.model_alias.session_alias,
        Format::middle_truncate(&wc.model_alias.real_model_id, 28)
    );
    let wc_sub = format!(
        "without_defaults={} · direct_net={} · subtask_depth={} · tools={}",
        wc.tools_without_defaults,
        wc.direct_network,
        wc.max_subtask_depth,
        wc.allowed_tools.len()
    );
    let eg_sub = format!(
        concat!(
            "3-OS backends: {} · Helper: {} · Initramfs: {}\n",
            "Pack verified: {} · NIC: off · Host shell fallback: never · Destroyed runs: {}\n",
            "Sealed VM floors preserved: {} MiB boot / {} MiB idle (Win {} MiB min)"
        ),
        eg.all_backends_count,
        eg.backend.helper_binary,
        eg.backend.initramfs_asset,
        eg.pack.signature_verified,
        eg.destroyed_sessions_count,
        eg.sealed_vm_boot_floor_mib,
        eg.sealed_vm_idle_floor_mib,
        eg.windows_min_dynamic_mib,
    );
    let mut b = FormPageBuilder::new("details-storage-guest")
        .gap(10.)
        .section("details-gatestore-card", "Encrypted Storage", cx)
        .kv(gs.backing_label.clone(), gs_sub, "", cx);
    if let Some(e) = err {
        b = b.child(
            div()
                .px_3()
                .pb_2()
                .text_xs()
                .font_medium()
                .text_color(cx.theme().danger)
                .child(format!("Storage error: {e}")),
        );
    }
    b.standalone(rec_card, cx)
        .section("details-worker-card", "Nanocode Worker Contract", cx)
        .kv(wc_head, wc_sub, "", cx)
        .section("details-guest-card", "Execution-Only Linux Guest", cx)
        .kv(eg.backend.display_name, eg_sub, "", cx)
        .finish(cx)
}
