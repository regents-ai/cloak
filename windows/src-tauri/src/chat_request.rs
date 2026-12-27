//! Build chat requests, keep attachments local and send local turns to the loopback server.

use super::{
    AppError, ChatAttachment, ChatAttachmentKind, ChatHistoryMessage, ChatRole, ChatTurnFailure,
    ChatTurnRequest, CloakConfig, CloakRuntime, DoorRoute, HeavyLeaseGuard, LeaseOutcome,
    LocalLoopbackClient, LocalReply, MAX_CHAT_HISTORY_CHARS, PrivacyShield, ResponseEffort,
    STAYED_LOCAL, find_curated_model, is_loopback_url, session_log, takes_response_effort,
};
use serde_json::{Value, json};
use std::sync::Arc;

pub(super) fn recent_history(history: &[ChatHistoryMessage]) -> &[ChatHistoryMessage] {
    let mut used = 0;
    let kept = history
        .iter()
        .rev()
        .take_while(|m| {
            used += m.sent().chars().count()
                + m.attachments
                    .iter()
                    .map(|f| f.text.chars().count())
                    .sum::<usize>();
            used <= MAX_CHAT_HISTORY_CHARS
        })
        .count();
    &history[history.len() - kept..]
}

pub(super) fn chat_scan_text(
    prompt: &str,
    attachments: &[ChatAttachment],
    notes: Option<&str>,
    history: &[ChatHistoryMessage],
) -> String {
    std::iter::once(prompt)
        .chain(attachments.iter().map(|f| f.text.as_str()))
        .chain(notes)
        .chain(history.iter().flat_map(|m| {
            std::iter::once(m.sent()).chain(m.attachments.iter().map(|f| f.text.as_str()))
        }))
        .collect::<Vec<_>>()
        .join("\n\n")
}

pub(super) fn attachments_stay_local(r: &ChatTurnRequest) -> bool {
    r.route == DoorRoute::Local
        || (r.attachments.is_empty() && r.history.iter().all(|m| m.attachments.is_empty()))
}

pub(super) fn sent_images(attachments: &[ChatAttachment]) -> impl Iterator<Item = (&str, &str)> {
    attachments
        .iter()
        .filter(|a| a.kind == ChatAttachmentKind::Image)
        .filter_map(|a| {
            Some((
                a.image_mime_type.as_deref().unwrap_or("image/png"),
                a.image_data_base64.as_deref()?,
            ))
        })
        .take(4)
}

pub(super) fn validate_local_image_limits(attachments: &[ChatAttachment]) -> Result<(), AppError> {
    if sent_images(attachments).fold(0usize, |t, (_, b)| t.saturating_add(b.len()))
        > 8 * 1024 * 1024
    {
        return Err(AppError::InvalidInput(
            "Attached images exceed the 8 MB per-message limit.".into(),
        ));
    }
    Ok(())
}

fn with_attachments(content: &str, attachments: &[ChatAttachment]) -> String {
    let files: Vec<String> = attachments
        .iter()
        .filter(|f| !f.text.is_empty())
        .map(|f| {
            format!(
                "### {}{}\n{}",
                f.name,
                if f.truncated { " (truncated)" } else { "" },
                f.text
            )
        })
        .collect();
    if files.is_empty() {
        content.into()
    } else {
        format!(
            "[Local Context — use when relevant to answer the user's request]\n\
             ## Attached Local Files\n{}\n[/Local Context]\n\nUser message:\n{content}",
            files.join("\n\n")
        )
    }
}

fn local_message_content(content: &str, attachments: &[ChatAttachment]) -> Value {
    let (text, images): (_, Vec<_>) = (
        with_attachments(content, attachments),
        sent_images(attachments).collect(),
    );
    if images.is_empty() {
        return Value::String(text);
    }
    let mut parts = vec![json!({ "type": "text", "text": text })];
    parts.extend(images.into_iter().map(|(mime, b64)| {
        json!({
            "type": "image_url",
            "image_url": { "url": format!("data:{mime};base64,{b64}") }
        })
    }));
    Value::Array(parts)
}

pub(super) fn local_chat_messages(
    local_context: Option<&str>,
    notes: Option<&str>,
    history: &[ChatHistoryMessage],
    prompt: &str,
    attachments: &[ChatAttachment],
) -> Vec<Value> {
    let mut out = Vec::new();
    let sys = match (local_context, notes) {
        (Some(lc), Some(n)) => Some(format!("{lc}\n\n{n}")),
        (a, b) => a.or(b).map(str::to_string),
    };
    if let Some(s) = sys {
        out.push(json!({ "role": "system", "content": s }));
    }
    for m in history {
        let content = if m.role == ChatRole::User {
            local_message_content(&m.content, &m.attachments)
        } else {
            Value::String(with_attachments(&m.content, &m.attachments))
        };
        out.push(json!({ "role": m.role, "content": content }));
    }
    out.push(json!({ "role": "user", "content": local_message_content(prompt, attachments) }));
    out
}

pub(super) fn blocks_before_send(r: &ChatTurnRequest, block_secrets: bool, secrets: usize) -> bool {
    r.route != DoorRoute::Local && block_secrets && secrets > 0 && !r.allow_scrub_and_send
}

fn chat_messages(notes: Option<&str>, history: &[ChatHistoryMessage], prompt: &str) -> Vec<Value> {
    notes
        .map(|c| json!({ "role": "system", "content": c }))
        .into_iter()
        .chain(history.iter().map(
            |m| json!({ "role": m.role, "content": with_attachments(m.sent(), &m.attachments) }),
        ))
        .chain([json!({ "role": "user", "content": prompt })])
        .collect()
}

pub(super) fn cloud_chat_messages(
    notes: Option<&str>,
    history: &[ChatHistoryMessage],
    prompt: &str,
    scrub_secrets: bool,
) -> Vec<Value> {
    if !scrub_secrets {
        return chat_messages(notes, history, prompt);
    }
    let scrub = |t: &str| PrivacyShield::scrub_secrets(t).0;
    let cleaned: Vec<_> = history
        .iter()
        .map(|m| ChatHistoryMessage {
            role: m.role,
            content: scrub(m.sent()),
            reworded: None,
            attachments: Vec::new(),
        })
        .collect();
    chat_messages(notes.map(scrub).as_deref(), &cleaned, &scrub(prompt))
}

pub(super) fn local_request_body(
    model: &str,
    messages: &[Value],
    effort: ResponseEffort,
    built_in: bool,
) -> Value {
    let mut body = json!({ "model": model, "messages": messages, "stream": true });
    if takes_response_effort(model) {
        if built_in {
            body["chat_template_kwargs"] = json!({ "reasoning_effort": effort });
        } else {
            body["reasoning_effort"] = json!(effort);
        }
    }
    body
}

pub(super) async fn dispatch_local_loopback(
    runtime: &CloakRuntime,
    cfg: &CloakConfig,
    requested_model: &str,
    messages: &[Value],
    local_secret_count: usize,
    on_text: impl FnMut(&str),
) -> LocalReply {
    let target = match cfg.local_server_url.as_deref() {
        Some(url) => is_loopback_url(url).then(|| {
            (
                "Local server".into(),
                url.into(),
                requested_model.into(),
                false,
            )
        }),
        None => {
            let m = runtime.managed_llama.status();
            m.base_url.filter(|_| m.running).map(|u| {
                (
                    format!("Built-in model ({})", m.gpu_backend.label()),
                    u,
                    m.model_name.unwrap_or_else(|| requested_model.into()),
                    true,
                )
            })
        }
    };
    if let Some((kind, base_url, model, built_in)) = target
        && let Ok(client) = LocalLoopbackClient::new(&base_url)
    {
        let mut _lease = None;
        if built_in {
            let st = runtime.managed_llama.status();
            let mid = st.model_id.as_deref().unwrap_or(&model);
            let est = find_curated_model(mid, None).map_or(4_294_967_296, |s| {
                (s.memory_gib.max(1.0) * 1_073_741_824.0) as u64
            });
            match HeavyLeaseGuard::try_acquire(
                Arc::clone(&runtime.memory_governor),
                cloak_core::HeavyModelKind::LocalChat,
                mid,
                est,
            ) {
                LeaseOutcome::Admitted(guard, plan) => {
                    if let Err(reason) = runtime.apply_eviction_plan(
                        &plan.evict_model_reservations,
                        &plan.evict_auxiliary_reservations,
                    ) {
                        return LocalReply {
                            reply: reason,
                            model,
                            guarantees: vec![STAYED_LOCAL.into(), kind, "$0.00".into()],
                            failure: Some(ChatTurnFailure::NotSent),
                            stopped: false,
                        };
                    }
                    _lease = Some(guard);
                }
                LeaseOutcome::Denied { reason } | LeaseOutcome::Unavailable(reason) => {
                    return LocalReply {
                        reply: reason,
                        model,
                        guarantees: vec![STAYED_LOCAL.into(), kind, "$0.00".into()],
                        failure: Some(ChatTurnFailure::NotSent),
                        stopped: false,
                    };
                }
            }
        }
        let body = serde_json::to_vec(&local_request_body(
            &model,
            messages,
            cfg.response_effort,
            built_in,
        ))
        .unwrap_or_default();
        let location = if built_in {
            STAYED_LOCAL
        } else {
            "Location unverified"
        };
        let guarantees = vec![location.into(), kind.clone(), "$0.00".into()];
        return match client.stream_chat_completions(&body, on_text).await {
            Ok(text) => {
                let ans = Some(text).filter(|t| !t.trim().is_empty());
                LocalReply {
                    failure: ans.is_none().then_some(ChatTurnFailure::MayHaveSent),
                    reply: ans
                        .unwrap_or_else(|| "The model returned an empty reply. Try again.".into()),
                    model,
                    guarantees,
                    stopped: false,
                }
            }
            Err(err) => {
                session_log::note("model", format!("{kind} could not answer: {err:?}"));
                LocalReply {
                    reply: "The model couldn't answer. Try again, or check it in Local Models."
                        .into(),
                    model,
                    guarantees,
                    failure: Some(ChatTurnFailure::MayHaveSent),
                    stopped: false,
                }
            }
        };
    }
    let secret_note = match local_secret_count {
        0 => String::new(),
        1 => " The secret Cloak found stayed on this PC.".into(),
        n => format!(" The {n} secrets Cloak found stayed on this PC."),
    };
    LocalReply {
        reply: format!(
            "No model on this PC is running.{secret_note}\n\n\
             Start one in **Local Models**, or choose one there from a server on this PC such as Ollama or LM Studio."
        ),
        model: requested_model.into(),
        guarantees: vec![
            STAYED_LOCAL.into(),
            "No local server yet".into(),
            "$0.00".into(),
        ],
        failure: Some(ChatTurnFailure::NotSent),
        stopped: false,
    }
}
