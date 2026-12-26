//! Review the folder context and cost before dispatch.
use super::*;

pub(super) fn cloud_review_cost(cap: Option<u64>) -> String {
    cap.map_or_else(
        || "Billed by provider".to_owned(),
        |v| format!("Up to {} per request", format_micro_usd(v)),
    )
}

pub(super) fn cloud_disclosure_card(
    t: &ConversationThread,
    ctx: &ChatCtx,
    cx: &App,
) -> Option<AnyElement> {
    let prev = t.cloud_inspector.as_ref()?;
    let (pending, rg) = (t.pending_cloud_prompt.clone(), t.active_run_generation);
    let (id1, id2, id3) = (t.id.clone(), t.id.clone(), t.id.clone());
    let approve = ctx.svc_act(
        "chat-cloud-approve-send",
        "Approve & Send",
        Btn::Primary,
        move |s| s.workspace_resolve_cloud_disclosure_for(&id1, rg, true, false),
    );
    let exclude = ctx.svc_act(
        "chat-cloud-exclude-folder",
        "Exclude folder",
        Btn::Ghost,
        move |s| s.workspace_resolve_cloud_disclosure_for(&id2, rg, false, true),
    );
    let local = ctx.act(
        "chat-cloud-continue-local",
        "Continue locally in new chat",
        Btn::Ghost,
        move |c, w, cx| {
            c.saved_work.update(cx, |e, cx| e.sync(w, cx));
            if c.service
                .workspace_resolve_cloud_disclosure_for(&id3, rg, false, false)
                .is_err()
            {
                c.notify(cx);
                return;
            }
            let next =
                c.service
                    .workspace_start_new_chat_for_route("local", "", pending.as_deref());
            c.switch_thread(next.active_thread_id, w, cx);
        },
    );
    let body = format!(
        "{} · {} · {} · {} · Excludes {}",
        prev.model_name,
        prev.transport_label,
        cloud_review_cost(prev.spend_cap_micros),
        prev.eligible_categories.join(", "),
        prev.excluded_categories.join(", ")
    );
    let acts = UiSurface::row_wrap()
        .child(approve)
        .child(exclude)
        .child(local)
        .into_any_element();
    let title = format!(
        "Send folder excerpts to {} ({})?",
        prev.provider_name, prev.destination_host
    );
    Some(
        UiSurface::col()
            .id("chat-cloud-disclosure-card")
            .gap_1p5()
            .when_some(t.pending_cloud_prompt.as_deref(), |c, p| {
                c.child(div().text_sm().child(format!(
                    "Message to send · “{}”",
                    Format::end_truncate(p, 160).replace(['\r', '\n'], " ")
                )))
            })
            .child(banner(
                NoticeTone::SecurityOrange,
                title,
                Some(body),
                Some(acts),
                cx,
            ))
            .into_any_element(),
    )
}
