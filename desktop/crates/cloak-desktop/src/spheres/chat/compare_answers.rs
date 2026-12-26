//! Reviewed "Ask stronger" handoff and side-by-side "Compare answers" workflows (#19).
//!
//! Never auto-spends on cloud: "Ask stronger" opens a linked cloud chat draft so the user reviews
//! the question, route, and price through normal Chat review before sending.

mod dialogs;

use super::receipt_evidence::{find_message_receipt, receipt_model_label};
use super::state::banner;
use super::{ChatCtx, ChatViewCtx};
use cloak_core::security_profile::SecurityProfile;
use cloak_desktop_service::domains::workspace_agent::catalog::{ROUTE_CATALOG, route_by_id};
use cloak_desktop_service::{
    AnswerComparisonLink, ConversationThread, DesktopService, TurnReceipt, WorkspaceMessage,
};
use cloak_ui_kit::{Btn, Format, NoticeTone, UiSurface};
use gpui_kit::*;

#[derive(Clone)]
pub(super) struct CloudCompareOption {
    pub(super) route_id: &'static str,
    pub(super) route_name: &'static str,
    pub(super) privacy_label: &'static str,
    pub(super) destination_host: &'static str,
    pub(super) transport_note: &'static str,
    pub(super) model_id: &'static str,
    pub(super) model_name: &'static str,
    pub(super) in_micro_per_1k: u64,
    pub(super) out_micro_per_1k: u64,
}

#[derive(Clone)]
pub(super) struct ResolvedComparisonPair {
    pub(super) local_thread_id: String,
    pub(super) local_title: String,
    pub(super) local_model: String,
    pub(super) local_question: String,
    pub(super) local_answer: Option<String>,
    pub(super) cloud_thread_id: String,
    pub(super) cloud_model: String,
    pub(super) cloud_question: String,
    pub(super) cloud_answer: Option<String>,
    pub(super) cloud_receipt: Option<TurnReceipt>,
}

pub(super) fn effective_profile(profile: SecurityProfile, paranoid: bool) -> SecurityProfile {
    if paranoid && profile == SecurityProfile::PrivateCloud {
        SecurityProfile::AnonCloud
    } else {
        profile
    }
}

pub(super) fn live_privacy_posture(ctx: &ChatCtx, cx: &App) -> (SecurityProfile, bool) {
    let s = ctx.parent.read(cx).session.read(cx);
    let paranoid = ctx.service.workspace_agent_snapshot().paranoid_mode;
    (
        effective_profile(s.security_profile, paranoid),
        s.offline_session_enforced,
    )
}

fn rate_for_micros(
    in_micro_per_1k: u64,
    out_micro_per_1k: u64,
    prompt_chars: usize,
) -> (String, Option<String>) {
    if in_micro_per_1k == 0 && out_micro_per_1k == 0 {
        return ("Price unavailable in local catalog".into(), None);
    }
    let in_mtok = in_micro_per_1k as f64 / 1_000.0;
    let out_mtok = out_micro_per_1k as f64 / 1_000.0;
    let rate = format!("${in_mtok:.2} in / ${out_mtok:.2} out per 1M");
    let prompt_toks = (prompt_chars as u64).div_ceil(4).max(1);
    let est_micros = prompt_toks
        .saturating_mul(in_micro_per_1k)
        .saturating_add(500u64.saturating_mul(out_micro_per_1k))
        .div_ceil(1_000)
        .max(1);
    let est = format!(
        "~{} est. (~500-token reply)",
        Format::usd_micros(est_micros)
    );
    (rate, Some(est))
}

pub(super) fn rate_for_option(
    opt: &CloudCompareOption,
    prompt_chars: usize,
) -> (String, Option<String>) {
    rate_for_micros(opt.in_micro_per_1k, opt.out_micro_per_1k, prompt_chars)
}

fn catalog_price_summary_for_thread(t: &ConversationThread, prompt_chars: usize) -> String {
    let route = route_by_id(t.effective_route_id());
    let req_id = t
        .locked_route
        .as_ref()
        .and_then(|l| l.model_id.as_deref())
        .filter(|s| !s.trim().is_empty())
        .or(t.selected_model_id.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let req_name = t.effective_model_name().trim();
    let model_def = route.models.iter().find(|m| {
        req_id.is_some_and(|id| m.id == id)
            || (req_id.is_none()
                && !req_name.is_empty()
                && (m.display_name == req_name || m.id == req_name))
    });
    let model_label = model_def
        .map(|m| m.display_name)
        .or((!req_name.is_empty()).then_some(req_name))
        .or(req_id)
        .unwrap_or(route.display_name);
    let price_part = match model_def {
        Some(m) => {
            let (rate, est) = rate_for_micros(
                m.input_micro_usd_per_1k,
                m.output_micro_usd_per_1k,
                prompt_chars,
            );
            match est {
                Some(estimate) => format!("{estimate} ({rate})"),
                None => rate,
            }
        }
        None => "Price unavailable in local catalog".into(),
    };
    format!(
        "{} ({}) · {} · {price_part}",
        route.display_name, route.destination_host, model_label
    )
}

pub(super) fn collect_allowed_cloud_options(
    profile: SecurityProfile,
    offline: bool,
) -> Vec<CloudCompareOption> {
    let mut out = Vec::new();
    for r in ROUTE_CATALOG {
        if !r.is_cloud || !r.is_allowed(profile, offline) {
            continue;
        }
        let transport_note = if r.requires_tor || profile == SecurityProfile::AnonCloud {
            "Tor"
        } else if r.blocks_tor() {
            "Direct HTTPS"
        } else {
            "Direct HTTPS / Tor per route settings"
        };
        for m in r.models {
            out.push(CloudCompareOption {
                route_id: r.route_id,
                route_name: r.display_name,
                privacy_label: r.privacy_label,
                destination_host: r.destination_host,
                transport_note,
                model_id: m.id,
                model_name: m.display_name,
                in_micro_per_1k: m.input_micro_usd_per_1k,
                out_micro_per_1k: m.output_micro_usd_per_1k,
            });
        }
    }
    out
}

fn preceding_user_question(t: &ConversationThread, asst_msg_id: u64) -> String {
    t.messages
        .iter()
        .rev()
        .find(|m| m.id < asst_msg_id && m.role == "user" && !m.content.trim().is_empty())
        .map(|m| m.content.clone())
        .unwrap_or_default()
}

fn first_cloud_answer_msg(cloud: &ConversationThread) -> Option<&WorkspaceMessage> {
    cloud
        .messages
        .iter()
        .find(|m| {
            m.role == "assistant"
                && !m.streaming
                && m.completion_status.is_none()
                && !m.content.trim().is_empty()
        })
        .or_else(|| {
            cloud
                .messages
                .iter()
                .find(|m| m.role == "assistant" && !m.streaming && !m.content.trim().is_empty())
        })
}

pub(super) fn switch_to_peer_thread(target_id: &str, ctx: &ChatCtx, w: &mut Window, cx: &mut App) {
    if !ctx.is_live_unlocked_normal(cx) {
        return;
    }
    ctx.saved_work.update(cx, |e, cx| e.sync(w, cx));
    let next = ctx
        .service
        .workspace_select_thread(target_id)
        .active_thread_id;
    ctx.switch_thread(next, w, cx);
}

fn cancel_comparison_draft(
    discard_tid: &str,
    canonical_draft: &str,
    has_attachments: bool,
    ctx: &ChatCtx,
    w: &mut Window,
    cx: &mut App,
) {
    if !ctx.is_live_unlocked_normal(cx) {
        return;
    }
    let live_changed = ctx.parent.read(cx).chat_input.read(cx).value().as_ref() != canonical_draft;
    if has_attachments || live_changed || ctx.saved_work.read(cx).has_local_work(cx) {
        ctx.saved_work
            .update(cx, |e, cx| e.delete(discard_tid, w, cx));
        return;
    }
    match ctx
        .service
        .workspace_discard_unsent_comparison_chat(discard_tid)
    {
        Ok((next_id, _)) => {
            super::popout::close_popout_for_thread(discard_tid, cx);
            ctx.switch_thread(next_id, w, cx);
        }
        Err(err) => ctx.toast(err, cx),
    }
}

fn resolve_from_cloud_thread(
    cloud: &ConversationThread,
    link: &AnswerComparisonLink,
    service: &DesktopService,
) -> ResolvedComparisonPair {
    let source_thread = service.workspace_thread_by_id(&link.source_thread_id);
    let matched_local_msg = source_thread.as_deref().and_then(|src| {
        if let Some(mid) = link.source_message_id {
            src.messages
                .iter()
                .find(|m| m.id == mid && m.role == "assistant" && !m.content.trim().is_empty())
        } else if link.source_turn_id.is_none() {
            src.messages
                .iter()
                .rev()
                .find(|m| m.role == "assistant" && !m.content.trim().is_empty())
        } else {
            None
        }
    });
    let local_answer = link
        .local_answer
        .clone()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| matched_local_msg.map(|m| m.content.clone()));
    let local_question = source_thread
        .as_deref()
        .zip(matched_local_msg)
        .map(|(src, m)| preceding_user_question(src, m.id))
        .filter(|s| !s.trim().is_empty())
        .or_else(|| link.question.clone().filter(|s| !s.trim().is_empty()))
        .unwrap_or_default();
    let local_title = link
        .source_thread_title
        .clone()
        .or_else(|| source_thread.as_deref().map(|s| s.title.clone()))
        .unwrap_or_else(|| "Local chat".into());
    let local_model = link
        .source_model
        .clone()
        .or_else(|| {
            source_thread
                .as_deref()
                .map(|s| s.effective_model_name().to_owned())
                .filter(|s| !s.trim().is_empty())
        })
        .unwrap_or_else(|| "On this device".into());
    let cloud_asst = first_cloud_answer_msg(cloud);
    let cloud_receipt = cloud_asst.and_then(|m| find_message_receipt(cloud, m.id).cloned());
    let cloud_model = cloud_receipt
        .as_ref()
        .map(receipt_model_label)
        .or_else(|| {
            let m = cloud.effective_model_name();
            (!m.trim().is_empty()).then(|| m.to_owned())
        })
        .or_else(|| link.target_model.clone())
        .unwrap_or_else(|| {
            route_by_id(cloud.effective_route_id())
                .display_name
                .to_owned()
        });
    let cloud_question = cloud_asst
        .map(|m| preceding_user_question(cloud, m.id))
        .filter(|s| !s.trim().is_empty())
        .or_else(|| (!cloud.draft.trim().is_empty()).then(|| cloud.draft.clone()))
        .or_else(|| link.question.clone().filter(|s| !s.trim().is_empty()))
        .unwrap_or_default();

    ResolvedComparisonPair {
        local_thread_id: link.source_thread_id.clone(),
        local_title,
        local_model,
        local_question,
        local_answer,
        cloud_thread_id: cloud.id.clone(),
        cloud_model,
        cloud_question,
        cloud_answer: cloud_asst.map(|m| m.content.clone()),
        cloud_receipt,
    }
}

pub(crate) fn render_ask_stronger_button(
    t: &ConversationThread,
    msg: &WorkspaceMessage,
    (profile, offline, disabled): (SecurityProfile, bool, bool),
    ctx: &ChatCtx,
) -> Option<AnyElement> {
    if msg.role == "user"
        || msg.streaming
        || msg.content.trim().is_empty()
        || !matches!(t.effective_route_id(), "local" | "external_local")
    {
        return None;
    }
    let has_cloud = ROUTE_CATALOG
        .iter()
        .any(|r| r.is_cloud && r.is_allowed(profile, offline) && !r.models.is_empty());
    let mid = msg.id;
    let source_tid = t.id.clone();
    let initial_q = preceding_user_question(t, mid);
    let tip = if has_cloud {
        "Open a reviewed cloud chat to compare a stronger model alongside this local reply"
    } else {
        "Allow cloud routes in Privacy settings (while online) to ask a stronger model"
    };
    Some(
        ctx.btn(
            format!("chat-ask-stronger-{mid}"),
            "Ask stronger…",
            Btn::Ghost,
            disabled || !has_cloud,
            move |c, w, cx| {
                dialogs::open_ask_stronger_dialog(
                    (source_tid.clone(), mid, initial_q.clone()),
                    (profile, offline),
                    c.clone(),
                    w,
                    cx,
                );
            },
        )
        .tooltip(tip)
        .into_any_element(),
    )
}

pub(crate) fn render_comparison_banner(
    t: &ConversationThread,
    vc: &ChatViewCtx<'_>,
    in_break: bool,
    cx: &App,
) -> Option<AnyElement> {
    let link = t.answer_comparison.as_ref()?;
    let pair = resolve_from_cloud_thread(t, link, vc.service);
    let ctx = vc.ctx();
    let has_local_thread = vc
        .service
        .workspace_thread_by_id(&pair.local_thread_id)
        .is_some();
    let can_compare = pair.local_answer.is_some() && pair.cloud_answer.is_some();
    let is_unstarted_draft =
        t.messages.is_empty() && t.locked_route.is_none() && !t.run_state.is_active();
    let live_draft = if vc.ui.read(cx).active_draft_thread_id == t.id {
        vc.chat_input.read(cx).value().to_string()
    } else {
        t.draft.clone()
    };
    let live_chars = live_draft.trim().chars().count();
    let eff_profile = effective_profile(vc.sess.security_profile, vc.ws.paranoid_mode);
    let route_allowed = route_by_id(t.effective_route_id())
        .is_allowed(eff_profile, vc.sess.offline_session_enforced);
    let price_line = catalog_price_summary_for_thread(t, live_chars);
    let title = format!("Continued from local chat “{}”", pair.local_title);
    let body = if can_compare {
        "Compare the on-device reply and cloud reply side by side. Local files and earlier local \
         turns stayed on this device."
            .to_owned()
    } else if is_unstarted_draft {
        if route_allowed {
            format!(
                "{price_line}. Nothing is sent automatically — review your question below, then \
                 choose Send to cloud to compare answers side by side."
            )
        } else {
            format!(
                "{price_line}. This cloud route is blocked under your current privacy settings."
            )
        }
    } else if pair.cloud_answer.is_none() && t.run_state.is_active() {
        "Waiting for the cloud reply to finish before comparing answers side by side.".to_owned()
    } else if pair.cloud_answer.is_none() {
        format!(
            "{price_line}. Review your question below, then send to compare answers side by side."
        )
    } else {
        "The original local reply is no longer available to compare.".to_owned()
    };
    let mut acts = UiSurface::row_wrap().gap_1();
    if can_compare {
        let p_cmp = pair.clone();
        let tid = t.id.clone();
        acts = acts.child(ctx.btn(
            "chat-compare-banner-open",
            "Compare answers",
            Btn::Primary,
            in_break,
            move |c, w, cx| {
                dialogs::open_compare_answers_dialog(p_cmp.clone(), tid.clone(), c.clone(), w, cx)
            },
        ));
    } else if is_unstarted_draft {
        let locked_or_break = in_break || vc.sess.locked;
        let send_disabled = locked_or_break
            || live_chars == 0
            || !route_allowed
            || t.draft_submission_busy()
            || !t.attachments.is_empty();
        acts = acts.child(ctx.btn(
            "chat-compare-banner-send",
            "Send to cloud",
            Btn::Primary,
            send_disabled,
            move |c, w, cx| {
                if !c.is_live_unlocked_normal(cx) {
                    return;
                }
                c.saved_work.update(cx, |e, cx| e.send(w, cx));
            },
        ));
        let discard_tid = t.id.clone();
        let canonical_draft = t.draft.clone();
        let has_attachments = !t.attachments.is_empty();
        acts = acts.child(ctx.btn(
            "chat-compare-banner-cancel",
            "Cancel draft",
            Btn::Ghost,
            locked_or_break,
            move |c, w, cx| {
                cancel_comparison_draft(&discard_tid, &canonical_draft, has_attachments, c, w, cx);
            },
        ));
    }
    if has_local_thread {
        let src_id = pair.local_thread_id.clone();
        acts = acts.child(ctx.btn(
            "chat-compare-banner-local",
            "Open local chat",
            Btn::Ghost,
            in_break,
            move |c, w, cx| switch_to_peer_thread(&src_id, c, w, cx),
        ));
    }
    Some(
        banner(
            NoticeTone::InfoBlue,
            title,
            Some(body),
            Some(acts.into_any_element()),
            cx,
        )
        .id("chat-answer-comparison-banner")
        .into_any_element(),
    )
}

pub(crate) fn render_compare_action_button(
    t: &ConversationThread,
    msg: &WorkspaceMessage,
    peers: &[(String, String, Option<u64>)],
    disabled: bool,
    ctx: &ChatCtx,
) -> Option<AnyElement> {
    if msg.role == "user" || msg.streaming || msg.content.trim().is_empty() {
        return None;
    }
    if let Some(link) = &t.answer_comparison {
        if first_cloud_answer_msg(t).map(|m| m.id) != Some(msg.id) {
            return None;
        }
        let pair = resolve_from_cloud_thread(t, link, &ctx.service);
        pair.local_answer.as_ref()?;
        let tid = t.id.clone();
        return Some(
            ctx.btn(
                format!("chat-compare-inline-{}", msg.id),
                "Compare answers",
                Btn::Ghost,
                disabled,
                move |c, w, cx| {
                    if c.is_live_unlocked_normal(cx) {
                        dialogs::open_compare_answers_dialog(
                            pair.clone(),
                            tid.clone(),
                            c.clone(),
                            w,
                            cx,
                        );
                    }
                },
            )
            .into_any_element(),
        );
    }

    let last_asst_id = t
        .messages
        .iter()
        .rev()
        .find(|m| m.role == "assistant" && !m.streaming && !m.content.trim().is_empty())
        .map(|m| m.id);
    let peer = peers.iter().find(|(_, _, src_mid)| {
        *src_mid == Some(msg.id) || (src_mid.is_none() && last_asst_id == Some(msg.id))
    })?;
    let (peer_tid, peer_lbl) = (peer.0.clone(), Format::end_truncate(&peer.1, 20));
    let cur_tid = t.id.clone();
    Some(
        ctx.btn(
            format!("chat-compare-peer-{}", msg.id),
            format!("Compare · {peer_lbl}"),
            Btn::Ghost,
            disabled,
            move |c, w, cx| {
                if !c.is_live_unlocked_normal(cx) {
                    return;
                }
                let Some(cloud) = c.service.workspace_thread_by_id(&peer_tid) else {
                    c.toast("Linked cloud conversation is no longer available.", cx);
                    return;
                };
                let Some(link) = cloud.answer_comparison.as_ref() else {
                    return;
                };
                let pair = resolve_from_cloud_thread(&cloud, link, &c.service);
                dialogs::open_compare_answers_dialog(pair, cur_tid.clone(), c.clone(), w, cx);
            },
        )
        .into_any_element(),
    )
}
