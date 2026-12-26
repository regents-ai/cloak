//! Attachment chips, draft feedback, inline text preview, and removal controls.

use super::*;

pub(super) fn attachment_list(
    v: &SavedThreadView,
    preview: Option<&str>,
    issue: Option<&'static str>,
    dis: bool,
    w: &Window,
    cx: &mut Context<SavedWork>,
) -> impl IntoElement {
    let atts = &v.thread.attachments;
    let agent = v.thread.mode == cloak_desktop_service::ChatMode::Agent;
    let names: Vec<_> = atts
        .iter()
        .map(|a| Format::middle_truncate(&a.filename, 24))
        .collect();
    let mut totals = BTreeMap::new();
    for name in &names {
        *totals.entry(name.to_ascii_lowercase()).or_insert(0) += 1;
    }
    let mut seen = BTreeMap::new();
    let mut warnings = Vec::new();
    let chips = UiSurface::row_wrap()
        .w_full()
        .gap_1()
        .children(atts.iter().zip(names).map(|(a, base)| {
            let (aid, sc, rev) = (a.id.clone(), v.scope.clone(), v.draft_rev);
            let key = base.to_ascii_lowercase();
            let (name, full) = if totals[&key] > 1 {
                let ord = seen.entry(key).or_insert(0);
                *ord += 1;
                (format!("{base} #{ord}"), format!("{} #{ord}", a.filename))
            } else {
                (base, a.filename.clone())
            };
            if a.supported
                && let Some(w) = &a.warning
            {
                warnings.push(format!("{name} · {w}"));
            }
            let lbl = if a.supported {
                let lim = match (a.text_content.is_none(), a.warning.as_deref()) {
                    (true, Some(w)) if w.contains("Local MP4 video") => " · local video",
                    (true, Some(w))
                        if w.starts_with("Local photo") || w.starts_with("Local image") =>
                    {
                        " · local vision"
                    }
                    (true, Some(w)) if w.contains("cannot read pixels") => " · image not sent",
                    (_, Some(w)) if w.contains("Truncated") => " · truncated",
                    (_, Some(_)) => " · limited",
                    _ => "",
                };
                format!("{name} ({}){lim}", Format::bytes(a.byte_len))
            } else {
                format!("{name} · unsupported")
            };
            let mut row = h_flex().min_w_0().items_center().gap_1();
            if a.text_content.as_deref().is_some_and(|s| !s.is_empty()) {
                let scope = sc.clone();
                let id = aid.clone();
                let selected = Some(id.as_str()) == preview;
                let action = if selected {
                    "Hide preview of"
                } else {
                    "Preview"
                };
                let label = format!("{action} {full}");
                row = row.child(
                    Btn::of(
                        format!("chat-att-preview-{id}"),
                        lbl,
                        if selected { Btn::Secondary } else { Btn::Ghost },
                        false,
                        cx.listener(move |t, _, _, cx| {
                            if t.showing(&scope, cx) {
                                t.attachment_preview = (!selected).then(|| id.clone());
                                cx.notify();
                            }
                        }),
                    )
                    .accessibility_label(label.clone())
                    .tooltip(label),
                );
            } else {
                row = row.child(UiSurface::quiet(lbl, cx));
            }
            row.child(
                Btn::close_icon(
                    format!("chat-att-{}", a.id),
                    format!("Remove {full}"),
                    14.,
                    cx.listener(move |t, _, w, cx| {
                        if t.showing(&sc, cx) {
                            t.message = t
                                .service
                                .workspace_remove_attachment_scoped(&sc, rev, &aid)
                                .err();
                            t.refresh(w, cx);
                        }
                    }),
                )
                .disabled(dis)
                .tooltip(format!("Remove {full}")),
            )
        }));
    let files = v_flex()
        .id("chat-attachment-list")
        .w_full()
        .gap_1()
        .max_h((w.viewport_size().height * 0.2).min(px(132.)))
        .overflow_y_scroll()
        .child(chips)
        .when_some(
            atts.iter()
                .find(|a| Some(a.id.as_str()) == preview)
                .and_then(|a| a.text_content.clone()),
            |el, text| el.child(UiSurface::inset_text(text, false, cx)),
        )
        .when(!warnings.is_empty(), |el| {
            el.child(UiSurface::quiet(warnings.join(" · "), cx).w_full())
        });
    v_flex()
        .w_full()
        .gap_1()
        .child(files)
        .when_some(issue, |el, reason| {
            el.child(sr_live("chat-attachment-issue", reason))
                .child(UiSurface::quiet(reason, cx).text_color(cx.theme().warning))
        })
        .when(agent && issue.is_none(), |el| {
            el.child(UiSurface::quiet("Read-only copy · for this turn", cx))
        })
}
