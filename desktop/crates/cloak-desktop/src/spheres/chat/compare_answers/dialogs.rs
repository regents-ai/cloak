//! Modal dialogs for "Ask a stronger model" route selection and side-by-side "Compare answers".

use super::{
    CloudCompareOption, ResolvedComparisonPair, collect_allowed_cloud_options, effective_profile,
    live_privacy_posture, rate_for_option, switch_to_peer_thread,
};
use crate::spheres::chat::ChatCtx;
use crate::spheres::chat::receipt_evidence::{
    format_receipt_cost_badge, locked_dialog, near_badge_spec, open_receipt_evidence_dialog,
    receipt_tokens_label, selectable_scroll_box,
};
use crate::spheres::chat::state::{banner, h_between, inset_box};
use cloak_core::security_profile::SecurityProfile;
use cloak_desktop_service::domains::workspace_agent::catalog::route_by_id;
use cloak_ui_kit::{Btn, ConfirmSheet, Format, NoticeTone, StatusPill, UiSurface};
use gpui_kit::base::{SelectableText, StyledExt as _};
use gpui_kit::component::{
    ActiveTheme as _, Sizable as _, WindowExt as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{Textarea, TextareaState},
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

struct AskStrongerDialogState {
    options: Vec<CloudCompareOption>,
    selected_ix: usize,
    question_input: Entity<TextareaState>,
    _question_obs: Subscription,
    error: Option<String>,
}

pub(super) fn open_ask_stronger_dialog(
    (source_tid, source_msg_id, initial_question): (String, u64, String),
    (profile, offline): (SecurityProfile, bool),
    ctx: ChatCtx,
    w: &mut Window,
    cx: &mut App,
) {
    if w.has_active_dialog(cx) || !ctx.is_live_unlocked_normal(cx) {
        return;
    }
    let live_ws = ctx.service.workspace_agent_snapshot();
    let eff_profile = effective_profile(profile, live_ws.paranoid_mode);
    let options = collect_allowed_cloud_options(eff_profile, offline);
    if options.is_empty() {
        ctx.toast(
            "No cloud routes are allowed under your current privacy settings.",
            cx,
        );
        return;
    }
    let q_inp = cx.new(|cx| TextareaState::new(w, cx).soft_wrap(true).rows(3));
    q_inp.update(cx, |s, cx| s.set_value(initial_question, w, cx));
    let dlg = cx.new(|cx| {
        let obs = cx.observe(&q_inp, |_, _, cx| cx.notify());
        AskStrongerDialogState {
            options,
            selected_ix: 0,
            question_input: q_inp,
            _question_obs: obs,
            error: None,
        }
    });
    w.open_dialog(cx, move |d, w, cx| {
        if !ctx.is_live_unlocked_normal(cx) {
            return locked_dialog(d, "Unlock Cloak to compare models.", cx);
        }
        let (live_profile, live_offline) = live_privacy_posture(&ctx, cx);
        let st = dlg.read(cx);
        let cur_q = st.question_input.read(cx).value().to_string();
        let cur_chars = cur_q.trim().chars().count();
        let selected = st.options.get(st.selected_ix).cloned();
        let selected_allowed = selected
            .as_ref()
            .is_some_and(|opt| route_by_id(opt.route_id).is_allowed(live_profile, live_offline));
        let err_msg = st.error.clone().or_else(|| {
            (!selected_allowed).then(|| {
                "The selected cloud route is not allowed under your current privacy settings."
                    .into()
            })
        });
        let q_inp = st.question_input.clone();

        let rows = st.options.iter().enumerate().map(|(ix, opt)| {
            let is_sel = ix == st.selected_ix;
            let dlg_c = dlg.clone();
            let (rate_summary, est_for_prompt) = rate_for_option(opt, cur_chars);
            let price_txt = est_for_prompt
                .as_deref()
                .map_or_else(|| rate_summary.clone(), |e| format!("{e} · {rate_summary}"));
            let left = v_flex()
                .flex_1()
                .min_w_0()
                .items_start()
                .child(div().text_xs().font_medium().child(opt.model_name))
                .child(UiSurface::quiet(
                    format!("{} · {} · {price_txt}", opt.route_name, opt.privacy_label),
                    cx,
                ));
            let b = Button::new(format!("chat-stronger-opt-{ix}"))
                .xsmall()
                .w_full()
                .child(left)
                .on_click(move |_, _, cx| {
                    dlg_c.update(cx, |s, cx| {
                        s.selected_ix = ix;
                        s.error = None;
                        cx.notify();
                    });
                });
            if is_sel { b.primary() } else { b.ghost() }
        });

        let mut body = ConfirmSheet::clamped_scroll("chat-ask-stronger-scroll", w)
            .gap_2p5()
            .child(banner(
                NoticeTone::InfoBlue,
                "Opens a linked cloud chat for your review",
                Some(
                    "Local files, AI profile, memory, and earlier local messages stay on this \
                     device. Nothing is sent or charged until you press Send in the new chat."
                        .into(),
                ),
                None,
                cx,
            ))
            .child(
                v_flex()
                    .w_full()
                    .gap_1()
                    .child(UiSurface::heading_xs("Question to review in cloud chat"))
                    .child(
                        Textarea::new(&q_inp)
                            .accessibility_id("chat-ask-stronger-question")
                            .aria_label("Question for stronger model")
                            .w_full()
                            .h(px(88.)),
                    ),
            )
            .child(
                v_flex()
                    .w_full()
                    .gap_1()
                    .child(UiSurface::heading_xs(
                        "Choose an allowed cloud model & review price",
                    ))
                    .child(
                        v_flex()
                            .id("chat-ask-stronger-models")
                            .w_full()
                            .max_h(px(190.))
                            .overflow_y_scroll()
                            .gap_1()
                            .children(rows),
                    ),
            );

        if let Some(opt) = &selected {
            let (rate_summary, est_for_prompt) = rate_for_option(opt, cur_chars);
            let mut details = vec![
                format!(
                    "Destination: {} ({})",
                    opt.destination_host, opt.transport_note
                ),
                format!("Privacy: {}", opt.privacy_label),
                format!("Published rate: {rate_summary}"),
            ];
            if let Some(est) = est_for_prompt {
                details.push(format!("Estimate for current question: {est}"));
            }
            body = body.child(
                inset_box(cx)
                    .p_2()
                    .child(UiSurface::heading_xs(format!(
                        "Selected · {}",
                        opt.model_name
                    )))
                    .children(details.into_iter().map(|l| UiSurface::quiet(l, cx))),
            );
        }
        if let Some(err) = err_msg {
            body = body.child(div().text_xs().text_color(cx.theme().danger).child(err));
        }

        let can_open = !cur_q.trim().is_empty() && selected.is_some() && selected_allowed;
        let (ctx_go, dlg_go, src_tid) = (ctx.clone(), dlg.clone(), source_tid.clone());
        let foot = h_flex()
            .w_full()
            .justify_end()
            .gap_2()
            .child(
                Btn::ghost("chat-ask-stronger-cancel", "Cancel", |_, w, cx| {
                    w.close_dialog(cx);
                })
                .small(),
            )
            .child(
                Btn::primary(
                    "chat-ask-stronger-open-chat",
                    "Open Cloud Chat for Review",
                    !can_open,
                    move |_, w, cx| {
                        if !ctx_go.is_live_unlocked_normal(cx) {
                            return;
                        }
                        let Some(opt) = selected.as_ref() else {
                            return;
                        };
                        let q = dlg_go.read(cx).question_input.read(cx).value().to_string();
                        ctx_go.saved_work.update(cx, |e, cx| e.sync(w, cx));
                        match ctx_go.service.workspace_start_stronger_comparison_chat(
                            &src_tid,
                            source_msg_id,
                            opt.route_id,
                            Some(opt.model_id),
                            opt.model_name,
                            &q,
                        ) {
                            Ok((new_tid, _)) => {
                                w.close_dialog(cx);
                                ctx_go.switch_thread(new_tid, w, cx);
                            }
                            Err(err) => {
                                dlg_go.update(cx, |s, cx| {
                                    s.error = Some(err);
                                    cx.notify();
                                });
                            }
                        }
                    },
                )
                .small(),
            );
        ConfirmSheet::dialog(d, "Ask a stronger model", 600.)
            .w((w.viewport_size().width - px(24.)).min(px(600.)))
            .child(body)
            .footer(foot)
            .on_ok(|_, _, _| false)
    });
}

fn non_empty<'a>(o: &'a Option<String>, fb: &'static str) -> &'a str {
    o.as_deref().filter(|s| !s.trim().is_empty()).unwrap_or(fb)
}

fn render_question_box(lq: &str, cq: &str, cx: &App) -> Option<Div> {
    if lq.is_empty() && cq.is_empty() {
        return None;
    }
    if lq.is_empty() || cq.is_empty() || lq == cq {
        let txt = if !cq.is_empty() { cq } else { lq };
        return Some(
            inset_box(cx)
                .p_2()
                .child(UiSurface::heading_xs("Question"))
                .child(div().text_sm().child(SelectableText::new(
                    "chat-compare-question-text",
                    SharedString::from(txt.to_owned()),
                ))),
        );
    }
    Some(
        inset_box(cx)
            .p_2()
            .gap_1()
            .child(UiSurface::heading_xs("Local question"))
            .child(div().text_xs().child(SelectableText::new(
                "chat-compare-local-question",
                SharedString::from(lq.to_owned()),
            )))
            .child(UiSurface::heading_xs("Cloud question sent"))
            .child(div().text_xs().child(SelectableText::new(
                "chat-compare-cloud-question",
                SharedString::from(cq.to_owned()),
            ))),
    )
}

pub(super) fn open_compare_answers_dialog(
    pair: ResolvedComparisonPair,
    current_thread_id: String,
    ctx: ChatCtx,
    w: &mut Window,
    cx: &mut App,
) {
    if w.has_active_dialog(cx) || !ctx.is_live_unlocked_normal(cx) {
        return;
    }
    w.open_dialog(cx, move |d, w, cx| {
        if !ctx.is_live_unlocked_normal(cx) {
            return locked_dialog(d, "Unlock Cloak to compare answers.", cx);
        }
        let p = &pair;
        let col_h = (w.viewport_size().height - px(300.))
            .max(px(160.))
            .min(px(360.));
        let local_body = non_empty(
            &p.local_answer,
            "The original local reply is no longer available.",
        );
        let cloud_body = non_empty(
            &p.cloud_answer,
            "Send your reviewed question in the cloud chat to see the stronger reply.",
        );
        let (cost_txt, cost_tone) = if p.cloud_answer.is_none() {
            ("Not sent yet".into(), NoticeTone::Neutral)
        } else {
            p.cloud_receipt
                .as_ref()
                .and_then(format_receipt_cost_badge)
                .unwrap_or_else(|| ("Cost not recorded".into(), NoticeTone::Neutral))
        };
        let cloud_meta = p.cloud_receipt.as_ref().map(|r| {
            receipt_tokens_label(r).map_or_else(
                || r.verification_status.clone(),
                |toks| format!("{} · {toks}", r.verification_status),
            )
        });
        let left_col = v_flex()
            .flex_1()
            .min_w_0()
            .gap_1p5()
            .child(
                h_between(6.)
                    .child(UiSurface::heading_xs(format!(
                        "On this device · {}",
                        p.local_model
                    )))
                    .child(StatusPill::label("$0.00", NoticeTone::LiveGreen, cx)),
            )
            .child(selectable_scroll_box(
                "chat-compare-local-scroll",
                "chat-compare-local-text",
                local_body,
                col_h,
                cx,
            ));

        let mut right_head = UiSurface::row_wrap()
            .gap_1()
            .items_center()
            .child(StatusPill::label(cost_txt, cost_tone, cx));
        if let Some(rcpt) = p.cloud_receipt.as_ref()
            && let Some(proof) = rcpt.near_proof.as_ref()
        {
            let (lbl, tone) = near_badge_spec(proof, &rcpt.verification_status);
            right_head = right_head.child(StatusPill::label(lbl, tone, cx));
        }
        let right_col = v_flex()
            .flex_1()
            .min_w_0()
            .gap_1p5()
            .child(
                h_between(6.)
                    .child(UiSurface::heading_xs(format!("Cloud · {}", p.cloud_model)))
                    .child(right_head),
            )
            .when_some(cloud_meta, |col, m| col.child(UiSurface::quiet(m, cx)))
            .child(selectable_scroll_box(
                "chat-compare-cloud-scroll",
                "chat-compare-cloud-text",
                cloud_body,
                col_h,
                cx,
            ));

        let q_box = render_question_box(p.local_question.trim(), p.cloud_question.trim(), cx);
        let body = v_flex().w_full().gap_2p5().children(q_box).child(
            h_flex()
                .w_full()
                .gap_3()
                .items_stretch()
                .child(left_col)
                .child(div().w(px(1.)).bg(cx.theme().border))
                .child(right_col),
        );

        let (peer_id, peer_lbl) = if current_thread_id == p.cloud_thread_id {
            (&p.local_thread_id, "Open local chat")
        } else {
            (&p.cloud_thread_id, "Open cloud chat")
        };
        let mut left_foot = h_flex().gap_2();
        if ctx.service.workspace_thread_by_id(peer_id).is_some() {
            let (target_id, ctx_nav) = (peer_id.clone(), ctx.clone());
            left_foot = left_foot.child(
                Btn::ghost("chat-compare-open-peer", peer_lbl, move |_, w, cx| {
                    w.close_dialog(cx);
                    switch_to_peer_thread(&target_id, &ctx_nav, w, cx);
                })
                .small(),
            );
        }
        if let Some(rcpt) = p.cloud_receipt.clone() {
            let svc = ctx.service.clone();
            let ev_lbl = Format::pick(rcpt.near_proof.is_some(), "Evidence", "Receipt");
            left_foot = left_foot.child(
                Btn::ghost("chat-compare-open-receipt", ev_lbl, move |_, w, cx| {
                    let (wh, r, s) = (w.window_handle(), rcpt.clone(), svc.clone());
                    w.close_dialog(cx);
                    cx.defer(move |cx| {
                        let _ = wh.update(cx, |_, w, cx| open_receipt_evidence_dialog(r, s, w, cx));
                    });
                })
                .small(),
            );
        }
        let foot = h_flex()
            .w_full()
            .justify_between()
            .gap_2()
            .child(left_foot)
            .child(
                Btn::primary("chat-compare-done", "Done", false, |_, w, cx| {
                    w.close_dialog(cx);
                })
                .small(),
            );
        ConfirmSheet::dialog(d, "Compare answers", 840.)
            .w((w.viewport_size().width - px(24.)).min(px(840.)))
            .child(body)
            .footer(foot)
            .on_ok(|_, _, _| false)
    });
}
