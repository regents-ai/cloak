//! Per-message price & NEAR verification displays (#12).
//!
//! Displays only actual recorded prices, tokens, provenance, and NEAR attestation/signature
//! evidence — never inventing a price or verification result.

use super::state::{h_between, inset_box, meta_chip};
use cloak_desktop_service::{
    ConversationThread, DesktopService, TurnNearProof, TurnReceipt, UsageKind, WorkspaceMessage,
};
use cloak_ui_kit::{Btn, ConfirmSheet, Format, NoticeTone, StatusPill, ThemeTokens, UiSurface};
use gpui_kit::base::SelectableText;
use gpui_kit::component::{
    ActiveTheme as _, Sizable as _, WindowExt as _, dialog::Dialog, h_flex, v_flex,
};
use gpui_kit::*;

pub(crate) fn locked_dialog(d: Dialog, msg: &'static str, cx: &App) -> Dialog {
    ConfirmSheet::dialog(d, "Cloak is locked", 420.)
        .child(UiSurface::quiet(msg, cx))
        .on_ok(|_, _, _| false)
}

pub(crate) fn selectable_scroll_box(
    id: &'static str,
    text_id: &'static str,
    body: &str,
    height: Pixels,
    cx: &App,
) -> Stateful<Div> {
    div()
        .id(id)
        .w_full()
        .h(height)
        .overflow_y_scroll()
        .p_2()
        .rounded(px(ThemeTokens::RADIUS_ROW))
        .bg(cx.theme().secondary)
        .text_sm()
        .child(SelectableText::new(
            text_id,
            SharedString::from(body.to_owned()),
        ))
}

pub(crate) fn find_message_receipt(t: &ConversationThread, msg_id: u64) -> Option<&TurnReceipt> {
    let expected = format!("turn-{msg_id}");
    t.turn_receipts.iter().rev().find(|r| r.turn_id == expected)
}

pub(crate) fn format_receipt_cost(r: &TurnReceipt) -> Option<String> {
    let micros = r.cost_micros?;
    Some(match r.usage_kind {
        UsageKind::Estimated => format!("~{} est.", Format::usd_micros(micros)),
        UsageKind::Observed | UsageKind::Unavailable => Format::usd_micros(micros),
    })
}

/// Formats recorded cost (USD, non-USD DIEM/ETH token, or explicit unknown cost) without inventing
/// a price when unavailable.
pub(crate) fn format_receipt_cost_badge(r: &TurnReceipt) -> Option<(String, NoticeTone)> {
    if let Some(usd) = format_receipt_cost(r) {
        return Some((usd, NoticeTone::Neutral));
    }
    for part in r.verification_status.split(" · ").map(str::trim) {
        if part.ends_with(" DIEM") || part.ends_with(" ETH") {
            return Some((part.to_owned(), NoticeTone::Neutral));
        }
    }
    if r.verification_status
        .to_ascii_lowercase()
        .contains("unknown")
    {
        return Some(("Cost unknown".into(), NoticeTone::SecurityOrange));
    }
    None
}

pub(crate) fn near_badge_spec(p: &TurnNearProof, status: &str) -> (&'static str, NoticeTone) {
    if p.signature_verified {
        let lbl = match p.signer_kind.as_deref() {
            Some("provider_tee") => "Model TEE signed",
            Some("gateway") => "Gateway signed",
            _ => "NEAR signed",
        };
        (lbl, NoticeTone::LiveGreen)
    } else if p.signer_kind.is_some()
        || p.signature_detail.is_some()
        || status.to_ascii_lowercase().contains("signature")
    {
        ("Signature unavailable", NoticeTone::SecurityOrange)
    } else {
        ("TEE attested", NoticeTone::InfoBlue)
    }
}

pub(crate) fn receipt_model_label(r: &TurnReceipt) -> String {
    match (r.requested_model.as_deref(), r.observed_model.as_deref()) {
        (Some(req), Some(obs)) if !obs.eq_ignore_ascii_case(req) => {
            format!("{obs} (requested {req})")
        }
        (_, Some(obs)) => obs.to_owned(),
        (Some(req), None) => req.to_owned(),
        (None, None) => r.answering_model.clone(),
    }
}

pub(crate) fn receipt_tokens_label(r: &TurnReceipt) -> Option<String> {
    if r.usage_kind == UsageKind::Unavailable
        || (r.input_tokens.is_none() && r.output_tokens.is_none())
    {
        return None;
    }
    let pfx = if r.usage_kind == UsageKind::Estimated {
        "~"
    } else {
        ""
    };
    let fmt = |v: Option<u64>| v.map_or_else(|| "—".into(), |n| format!("{pfx}{n}"));
    Some(format!(
        "{} in / {} out",
        fmt(r.input_tokens),
        fmt(r.output_tokens)
    ))
}

pub(crate) fn combine_details(a: Option<AnyElement>, b: Option<AnyElement>) -> Option<AnyElement> {
    match (a, b) {
        (Some(x), Some(y)) => Some(
            v_flex()
                .w_full()
                .min_w_0()
                .gap_1()
                .child(x)
                .child(y)
                .into_any_element(),
        ),
        (Some(x), None) | (None, Some(x)) => Some(x),
        (None, None) => None,
    }
}

pub(crate) fn render_message_receipt_bar(
    prefix: &str,
    t: &ConversationThread,
    msg: &WorkspaceMessage,
    interactive: bool,
    service: &DesktopService,
    cx: &App,
) -> Option<AnyElement> {
    if msg.role == "user" || msg.streaming {
        return None;
    }
    let rcpt = find_message_receipt(t, msg.id)?;
    let cost_badge = format_receipt_cost_badge(rcpt);
    let tokens_lbl = receipt_tokens_label(rcpt);
    if cost_badge.is_none() && rcpt.near_proof.is_none() && tokens_lbl.is_none() {
        return None;
    }
    let tok = ThemeTokens::of(cx);
    let tnum = ThemeTokens::tabular_nums();
    let mut bar = UiSurface::row_wrap()
        .id(format!("{prefix}-msg-receipt-bar-{}", msg.id))
        .w_full()
        .gap_1()
        .items_center();
    if let Some((cost, tone)) = cost_badge {
        if tone == NoticeTone::Neutral {
            bar = bar.child(meta_chip(cost, tok.fg, cx).font_features(tnum.clone()));
        } else {
            bar = bar.child(StatusPill::label(cost, tone, cx));
        }
    }
    if let Some(proof) = &rcpt.near_proof {
        let (lbl, tone) = near_badge_spec(proof, &rcpt.verification_status);
        bar = bar.child(StatusPill::label(lbl, tone, cx));
    }
    if let Some(toks) = tokens_lbl {
        bar = bar.child(meta_chip(toks, tok.muted_fg, cx).font_features(tnum));
    }
    if interactive {
        let cloned = rcpt.clone();
        let svc = service.clone();
        let btn_lbl = Format::pick(rcpt.near_proof.is_some(), "Evidence", "Receipt");
        bar = bar.child(Btn::ghost(
            format!("{prefix}-msg-receipt-btn-{}", msg.id),
            btn_lbl,
            move |_, w, cx| open_receipt_evidence_dialog(cloned.clone(), svc.clone(), w, cx),
        ));
    }
    Some(bar.into_any_element())
}

pub(crate) fn open_receipt_evidence_dialog(
    receipt: TurnReceipt,
    service: DesktopService,
    w: &mut Window,
    cx: &mut App,
) {
    if w.has_active_dialog(cx) || !service.snapshot().is_ok_and(|s| !s.locked) {
        return;
    }
    w.open_dialog(cx, move |d, w, cx| {
        if !service.snapshot().is_ok_and(|s| !s.locked) {
            return locked_dialog(d, "Unlock Cloak to inspect receipts.", cx);
        }
        let r = &receipt;
        let cost_text = format_receipt_cost_badge(r)
            .map(|(c, _)| c)
            .unwrap_or_else(|| "Not recorded".into());
        let tokens_text = receipt_tokens_label(r).unwrap_or_else(|| "Not recorded".into());
        let mut summary_lines = vec![
            format!("Model: {}", receipt_model_label(r)),
            format!("Privacy: {}", r.privacy_label),
            format!("Recorded cost: {cost_text}"),
            format!("Tokens: {tokens_text}"),
            format!("Status: {}", r.verification_status),
            format!("Recorded at: {}", r.timestamp),
        ];
        if let Some(host) = r.served_host.as_deref().filter(|s| !s.trim().is_empty()) {
            summary_lines.insert(2, format!("Provider / rail: {host}"));
        }

        let mut body = ConfirmSheet::clamped_scroll("chat-receipt-evidence-scroll", w)
            .gap_2p5()
            .child(
                inset_box(cx)
                    .p_2p5()
                    .child(UiSurface::heading_xs("Recorded Receipt"))
                    .children(summary_lines.into_iter().map(|line| {
                        UiSurface::quiet(line, cx).font_features(ThemeTokens::tabular_nums())
                    })),
            );

        if let Some(p) = &r.near_proof {
            let (badge, tone) = near_badge_spec(p, &r.verification_status);
            let mut near_box = inset_box(cx).p_2p5().gap_1p5().child(
                h_between(8.)
                    .child(UiSurface::heading_xs("NEAR Verification Evidence"))
                    .child(StatusPill::label(badge, tone, cx)),
            );
            let sig_line = if p.signature_verified {
                format!(
                    "Verified ({} · {})",
                    p.signing_algo.as_deref().unwrap_or("ed25519"),
                    p.signer_kind.as_deref().unwrap_or("enclave"),
                )
            } else {
                p.signature_detail.as_deref().map_or_else(
                    || "Response signature was not verified for this reply.".into(),
                    |detail| format!("Signature not verified: {detail}"),
                )
            };
            near_box = near_box.child(UiSurface::quiet(sig_line, cx));
            if p.model_servers > 0 || p.gpus > 0 {
                let hw = format!(
                    "Attested hardware: {} server(s), {} GPU(s){}",
                    p.model_servers,
                    p.gpus,
                    Format::pick(p.hybrid_pqc, " · PQ-TLS", ""),
                );
                near_box = near_box.child(UiSurface::quiet(hw, cx));
            } else if p.hybrid_pqc {
                near_box = near_box.child(UiSurface::quiet("Transport: Hybrid PQ-TLS", cx));
            }
            let crypto_fields = [
                (
                    "tls",
                    "gatewayTlsSha256",
                    (!p.gateway_tls_key_sha256.trim().is_empty())
                        .then_some(p.gateway_tls_key_sha256.as_str()),
                ),
                (
                    "model-key",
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
            for (k, lbl, val) in crypto_fields {
                if let Some(v) = val {
                    near_box = near_box.child(UiSurface::selectable_mono(
                        format!("chat-evidence-{k}-{}", r.turn_id),
                        format!("{lbl}: {v}"),
                        cx,
                    ));
                }
            }
            near_box = near_box.child(UiSurface::quiet(
                "Proves enclave server and response signature when verified; does not prove \
                 model weights or host non-retention.",
                cx,
            ));
            body = body.child(near_box);
        }

        let foot = h_flex().w_full().justify_end().child(
            Btn::primary("chat-receipt-evidence-done", "Done", false, |_, w, cx| {
                w.close_dialog(cx);
            })
            .small(),
        );
        ConfirmSheet::dialog(d, "Message Receipt & Verification", 560.)
            .w((w.viewport_size().width - px(24.)).min(px(560.)))
            .child(body)
            .footer(foot)
            .on_ok(|_, _, _| false)
    });
}
