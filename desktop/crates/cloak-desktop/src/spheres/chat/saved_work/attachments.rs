//! Attachment chips, Agent text-limit checks, inline text preview, and removal controls.

use super::*;

pub(super) fn attachment_list(
    v: &SavedThreadView,
    preview: Option<&str>,
    dis: bool,
    w: &Window,
    cx: &mut Context<SavedWork>,
) -> impl IntoElement {
    let atts = &v.thread.attachments;
    let mut totals: BTreeMap<String, usize> = BTreeMap::new();
    for a in atts {
        *totals.entry(a.filename.to_ascii_lowercase()).or_insert(0) += 1;
    }
    let mut seen: BTreeMap<String, usize> = BTreeMap::new();
    let mut warnings: Vec<String> = atts
        .iter()
        .filter_map(|a| {
            a.warning
                .as_ref()
                .map(|w| format!("{} · {w}", Format::middle_truncate(&a.filename, 24)))
        })
        .collect();
    let agent = v.thread.mode == cloak_desktop_service::ChatMode::Agent;
    if agent {
        const LIMIT: usize = 32 * 1024;
        let mut bytes = 2;
        for a in atts.iter().filter(|a| a.supported) {
            let name = a.filename.rsplit(['/', '\\']).next().unwrap_or_default();
            let txt = a.text_content.as_deref().unwrap_or_default();
            if txt.is_empty() {
                if a.warning.is_none() {
                    warnings.push(format!(
                        "{} · no readable text",
                        Format::middle_truncate(name, 20)
                    ));
                }
            } else if a.warning.is_some()
                || txt.len() as u64 != a.byte_len
                || name.to_ascii_lowercase().ends_with(".pdf")
                || txt.starts_with("%PDF-")
                || txt
                    .chars()
                    .any(|c| c.is_control() && !matches!(c, '\r' | '\n' | '\t'))
            {
                warnings.push(format!(
                    "{} · needs complete UTF-8 text",
                    Format::middle_truncate(name, 20)
                ));
            }
            if a.byte_len > LIMIT as u64 {
                bytes = LIMIT + 1;
            } else if bytes <= LIMIT {
                let row = serde_json::json!({
                    "basename": name, "sha256": "0".repeat(64), "bytes": a.byte_len, "text": txt,
                });
                bytes += usize::from(bytes > 2) + row.to_string().len();
            }
        }
        if bytes > LIMIT {
            warnings.push(
                "Over Agent’s 32 KiB limit with file details. Remove files or shorten the text."
                    .into(),
            );
        }
    }
    let chips = UiSurface::row_wrap()
        .w_full()
        .gap_1()
        .children(atts.iter().map(|a| {
            let (aid, sc, rev, key) = (
                a.id.clone(),
                v.scope.clone(),
                v.draft_rev,
                a.filename.to_ascii_lowercase(),
            );
            let ord = {
                let c = seen.entry(key.clone()).or_insert(0);
                *c += 1;
                *c
            };
            let cap = if agent {
                14
            } else if a.supported {
                24
            } else {
                20
            };
            let base = Format::middle_truncate(&a.filename, cap);
            let name = if totals.get(&key).copied().unwrap_or(0) > 1 {
                format!("{base} #{ord}")
            } else {
                base
            };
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
                format!("{name} · unavailable")
            };
            let mut row = h_flex();
            if a.text_content.as_deref().is_some_and(|s| !s.is_empty()) {
                let scope = sc.clone();
                let id = aid.clone();
                let selected = Some(id.as_str()) == preview;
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
                    .tooltip(if selected {
                        "Hide preview"
                    } else {
                        "Preview text"
                    }),
                );
            } else {
                row = row.child(UiSurface::quiet(lbl, cx));
            }
            row.child(
                Btn::of(
                    format!("chat-att-{}", a.id),
                    "×",
                    if a.supported { Btn::Ghost } else { Btn::Danger },
                    dis,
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
                .tooltip(format!("Remove {}", a.filename)),
            )
        }));
    v_flex()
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
        .when(agent, |el| {
            el.child(UiSurface::quiet("Read-only copy · for this turn", cx))
        })
        .when(!warnings.is_empty(), |el| {
            el.child(UiSurface::quiet(warnings.join(" · "), cx).w_full())
        })
}
