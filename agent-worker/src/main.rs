//! `cloak-agent`: isolated, memory-only Nanocode Pi worker speaking framed JSON on stdio.

mod memory_store;
mod pipe;
mod tools;

use std::process::ExitCode;
use std::sync::Arc;

use agent_protocol::{
    FrameValidator, HostMessage, MAX_FRAME_BYTES, ProtocolError, TurnEndStatus, UsageSummary,
    WORKER_INTERNAL_MODEL_ID, WorkerCapabilities, WorkerEnvelope, WorkerMessage, WorkerProfile,
};
use nanocode::agent::PromptRequest;
use nanocode::agent::events::AgentEvent;
use nanocode::pi::{CacheRetention, OpenAiEndpoint, Pi, PiHarness};
use nanocode::{Agent, AgentEvents, Runtime, RuntimeBuilder};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::{Notify, mpsc};
use tokio::task::JoinHandle;

use crate::memory_store::{CloakWorkerDefaults, install_memory_only_external_store};
use crate::pipe::{
    ModelReply, PipeBridge, PipeModelSender, RejectSender, ToolReply, read_host_frame,
    write_worker_frame,
};
use crate::tools::{
    build_profile_tools_with_peer, profile_instructions_with_peer, profile_tool_names_with_peer,
};

fn parse_launch_profile(args: &[String]) -> Result<WorkerProfile, String> {
    let mut iter = args.iter().skip(1);
    let mut profile: Option<WorkerProfile> = None;
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--profile" => {
                let raw = iter
                    .next()
                    .ok_or_else(|| "Missing value after --profile.".to_owned())?;
                profile = Some(
                    WorkerProfile::parse_cli(raw)
                        .ok_or_else(|| format!("Unsupported worker profile '{raw}'."))?,
                );
            }
            other if other.starts_with("--profile=") => {
                let raw = &other["--profile=".len()..];
                profile = Some(
                    WorkerProfile::parse_cli(raw)
                        .ok_or_else(|| format!("Unsupported worker profile '{raw}'."))?,
                );
            }
            other => {
                return Err(format!("Unsupported argument '{other}'."));
            }
        }
    }
    profile.ok_or_else(|| {
        "Required --profile <project_agent|select_passages|workspace|assistant|consult>.".to_owned()
    })
}

fn format_turn_prompt(
    profile: WorkerProfile,
    prompt: &str,
    context_notes: &[String],
    passage_count: usize,
) -> String {
    let mut sections = Vec::new();
    if !context_notes.is_empty() {
        sections.push(format!(
            "Verified host updates since the prior turn:\n{}",
            context_notes.join("\n")
        ));
    }
    match profile {
        WorkerProfile::ProjectAgent
        | WorkerProfile::Workspace
        | WorkerProfile::Assistant
        | WorkerProfile::Consult => {
            sections.push(prompt.to_owned());
        }
        WorkerProfile::SelectPassages => {
            sections.push(format!(
                "Question: {prompt}\nThere are {passage_count} numbered source passages available via `read_passages`."
            ));
        }
    }
    sections.join("\n\n")
}

fn parse_selected_passages(raw: &str, max_count: usize) -> Result<Vec<usize>, String> {
    let trimmed = raw.trim();
    let owned: String;
    let body = if trimmed.starts_with("```") && trimmed.ends_with("```") {
        let lines: Vec<&str> = trimmed.lines().collect();
        if lines.len() >= 3 {
            owned = lines[1..lines.len() - 1].join("\n");
            owned.trim()
        } else {
            trimmed
        }
    } else {
        trimmed
    };
    let parsed: Vec<usize> = serde_json::from_str(body)
        .map_err(|_| "Model did not return a valid JSON array of passage numbers.".to_owned())?;
    let mut seen = std::collections::HashSet::new();
    for &id in &parsed {
        if id == 0 || id > max_count || !seen.insert(id) {
            return Err("Model returned out-of-range or duplicate passage numbers.".into());
        }
    }
    Ok(parsed)
}

async fn run_worker_session<R, W>(
    profile: WorkerProfile,
    mut reader: R,
    mut writer: W,
) -> Result<(), String>
where
    R: AsyncRead + Unpin + Send + 'static,
    W: AsyncWrite + Unpin + Send + 'static,
{
    install_memory_only_external_store();

    let Some(first) = read_host_frame(&mut reader)
        .await
        .map_err(|e| format!("Handshake read failed: {e}"))?
    else {
        return Ok(());
    };

    let (hello_req_id, session_id, instructions_override, peer_handoffs_enabled) = match &first.body
    {
        HostMessage::Hello {
            request_id,
            profile: req_profile,
            instructions_override,
            peer_handoffs_enabled,
            ..
        } => {
            if *req_profile != profile {
                return Err(format!(
                    "Profile mismatch: launched as {}, hello requested {}.",
                    profile.as_str(),
                    req_profile.as_str()
                ));
            }
            (
                request_id.clone(),
                first.session_id.clone(),
                instructions_override.clone(),
                *peer_handoffs_enabled
                    && matches!(
                        profile,
                        WorkerProfile::ProjectAgent | WorkerProfile::Workspace
                    ),
            )
        }
        _ => return Err("First frame must be `hello`.".into()),
    };

    let mut validator = FrameValidator::new(session_id.clone());
    validator
        .validate_host(&first)
        .map_err(|e| format!("Invalid hello frame: {e}"))?;

    let (out_tx, mut out_rx) = mpsc::unbounded_channel::<WorkerEnvelope>();
    let writer_task: JoinHandle<Result<(), String>> = tokio::spawn(async move {
        while let Some(env) = out_rx.recv().await {
            if let Err(err) = write_worker_frame(&mut writer, &env).await {
                return Err(format!("Write frame failed: {err}"));
            }
        }
        Ok(())
    });

    let bridge = Arc::new(PipeBridge::new(session_id.clone(), out_tx));
    let on_staged = Arc::new(Notify::new());
    let tools = build_profile_tools_with_peer(
        profile,
        peer_handoffs_enabled,
        Arc::clone(&bridge),
        Arc::clone(&on_staged),
    )
    .map_err(|e| format!("Failed constructing worker tools: {e}"))?;
    let instructions = profile_instructions_with_peer(
        profile,
        peer_handoffs_enabled,
        instructions_override.as_deref(),
    );

    let pi_harness = PiHarness::new()
        .openai(OpenAiEndpoint {
            base_url: "https://cloak.invalid/v1".into(),
            api_key: None,
            subscription: false,
            model_prefix: None,
        })
        .sender(Arc::new(PipeModelSender::new(Arc::clone(&bridge))))
        .anthropic_sender(Arc::new(RejectSender::new("Anthropic route disabled.")))
        .google_sender(Arc::new(RejectSender::new("Google route disabled.")))
        .tools(tools)
        .instructions(instructions)
        .cache_retention(CacheRetention::None)
        .headless(true)
        .workspace("/cloak-virtual-workspace");

    let runtime: Runtime<CloakWorkerDefaults> =
        RuntimeBuilder::<nanocode::Unselected, CloakWorkerDefaults>::default()
            .harness(pi_harness)
            .build()
            .map_err(|e| format!("Failed building Nanocode runtime: {e}"))?;

    let (agent, mut events): (Agent, AgentEvents) = runtime
        .spawn()
        .backend::<Pi>()
        .model(WORKER_INTERNAL_MODEL_ID.to_owned())
        .build()
        .await
        .map_err(|e| format!("Failed spawning Pi session: {e}"))?;

    let capabilities = WorkerCapabilities {
        profile,
        tools: profile_tool_names_with_peer(profile, peer_handoffs_enabled),
        memory_only: true,
        max_frame_bytes: MAX_FRAME_BYTES,
    };
    bridge.emit(
        None,
        WorkerMessage::Ready {
            request_id: hello_req_id,
            profile,
            capabilities,
        },
    )?;

    let (event_tx, mut event_rx) = mpsc::unbounded_channel::<AgentEvent>();
    let event_pump = tokio::spawn(async move {
        while let Some(ev) = events.recv().await {
            if event_tx.send(ev).is_err() {
                break;
            }
        }
    });

    let mut active_task: Option<JoinHandle<bool>> = None;

    while let Some(frame) = read_host_frame(&mut reader)
        .await
        .map_err(|e| format!("Frame read error: {e}"))?
    {
        if let Err(err) = validator.validate_host(&frame) {
            let _ = bridge.emit(
                frame.run_id.clone(),
                WorkerMessage::Failed {
                    request_id: Some(frame.body.request_id().to_owned()),
                    error: ProtocolError::new("protocol_violation", err.to_string()),
                    fatal: true,
                },
            );
            break;
        }

        match frame.body {
            HostMessage::Hello { request_id, .. } => {
                let _ = bridge.emit(
                    None,
                    WorkerMessage::Failed {
                        request_id: Some(request_id),
                        error: ProtocolError::new("duplicate_hello", "Session already negotiated."),
                        fatal: false,
                    },
                );
            }
            HostMessage::Turn {
                request_id,
                prompt,
                context_notes,
                passages,
                passage_count,
            } => {
                if active_task.as_ref().is_some_and(|h| !h.is_finished()) {
                    let _ = bridge.emit(
                        frame.run_id.clone(),
                        WorkerMessage::Failed {
                            request_id: Some(request_id),
                            error: ProtocolError::new("busy", "A turn is already active."),
                            fatal: false,
                        },
                    );
                    continue;
                }
                let run_id = frame.run_id.clone().unwrap_or_default();
                validator.set_active_run(Some(run_id.clone()));
                bridge.start_run(run_id.clone());

                let resolved_passage_count =
                    passage_count.unwrap_or_else(|| passages.as_ref().map_or(0, Vec::len));
                let prompt_text =
                    format_turn_prompt(profile, &prompt, &context_notes, resolved_passage_count);
                let passage_count = resolved_passage_count;
                let agent_clone = agent.clone();
                let bridge_clone = Arc::clone(&bridge);
                let staged_notify = Arc::clone(&on_staged);
                while event_rx.try_recv().is_ok() {}

                active_task = Some(tokio::spawn(async move {
                    let staged_fut = staged_notify.notified();
                    tokio::pin!(staged_fut);
                    staged_fut.as_mut().enable();

                    let req = PromptRequest::new(prompt_text).request_id(request_id);
                    let turn = match agent_clone.prompt(req).await {
                        Ok(turn) => turn,
                        Err(err) => {
                            let (mc, tc) = bridge_clone.counts();
                            bridge_clone.finish_run();
                            let _ = bridge_clone.emit(
                                Some(run_id),
                                WorkerMessage::TurnEnded {
                                    status: TurnEndStatus::Failed,
                                    idle: true,
                                    answer: None,
                                    selected_passages: None,
                                    staged_proposal: false,
                                    usage: Some(UsageSummary {
                                        input_tokens: 0,
                                        output_tokens: 0,
                                        model_calls: mc,
                                        tool_calls: tc,
                                    }),
                                    error: Some(ProtocolError::new(
                                        "turn_start_failed",
                                        err.to_string(),
                                    )),
                                },
                            );
                            return true;
                        }
                    };

                    let mut turn_res = Box::pin(turn.result());

                    let outcome = if bridge_clone.is_proposal_staged() {
                        None
                    } else {
                        tokio::select! {
                            biased;
                            () = &mut staged_fut => None,
                            res = &mut turn_res => Some(res),
                        }
                    };
                    let idle = outcome.is_some()
                        || tokio::time::timeout(std::time::Duration::from_secs(2), async {
                            let cancelled = agent_clone.cancel_active_turn().await.is_ok();
                            // A cancelled result is expected. We still have to observe it.
                            let _ = turn_res.await;
                            cancelled
                        })
                        .await
                        .unwrap_or(false);

                    let (model_calls, tool_calls) = bridge_clone.counts();
                    let staged = bridge_clone.is_proposal_staged();
                    let cancelled = bridge_clone.is_cancelled();
                    bridge_clone.finish_run();

                    if staged {
                        let _ = bridge_clone.emit(
                            Some(run_id),
                            WorkerMessage::TurnEnded {
                                status: TurnEndStatus::StagedProposal,
                                idle,
                                answer: None,
                                selected_passages: None,
                                staged_proposal: true,
                                usage: Some(UsageSummary {
                                    input_tokens: 0,
                                    output_tokens: 0,
                                    model_calls,
                                    tool_calls,
                                }),
                                error: None,
                            },
                        );
                        return idle;
                    }

                    match outcome {
                        Some(Ok(result)) => {
                            let text = result.final_message().to_owned();
                            let (in_tok, out_tok) = result
                                .usage()
                                .map_or((0, 0), |u| (u.input_tokens(), u.output_tokens()));
                            let usage = UsageSummary {
                                input_tokens: in_tok,
                                output_tokens: out_tok,
                                model_calls,
                                tool_calls,
                            };
                            if profile == WorkerProfile::SelectPassages {
                                match parse_selected_passages(&text, passage_count) {
                                    Ok(ids) => {
                                        let _ = bridge_clone.emit(
                                            Some(run_id.clone()),
                                            WorkerMessage::Answer {
                                                text: text.clone(),
                                                reasoning: None,
                                                selected_passages: Some(ids.clone()),
                                            },
                                        );
                                        let _ = bridge_clone.emit(
                                            Some(run_id),
                                            WorkerMessage::TurnEnded {
                                                status: TurnEndStatus::Completed,
                                                idle: true,
                                                answer: Some(text),
                                                selected_passages: Some(ids),
                                                staged_proposal: false,
                                                usage: Some(usage),
                                                error: None,
                                            },
                                        );
                                    }
                                    Err(msg) => {
                                        let _ = bridge_clone.emit(
                                            Some(run_id),
                                            WorkerMessage::TurnEnded {
                                                status: TurnEndStatus::Failed,
                                                idle: true,
                                                answer: None,
                                                selected_passages: None,
                                                staged_proposal: false,
                                                usage: Some(usage),
                                                error: Some(ProtocolError::new(
                                                    "invalid_passage_selection",
                                                    msg,
                                                )),
                                            },
                                        );
                                    }
                                }
                            } else {
                                let _ = bridge_clone.emit(
                                    Some(run_id.clone()),
                                    WorkerMessage::Answer {
                                        text: text.clone(),
                                        reasoning: None,
                                        selected_passages: None,
                                    },
                                );
                                let _ = bridge_clone.emit(
                                    Some(run_id),
                                    WorkerMessage::TurnEnded {
                                        status: TurnEndStatus::Completed,
                                        idle: true,
                                        answer: Some(text),
                                        selected_passages: None,
                                        staged_proposal: false,
                                        usage: Some(usage),
                                        error: None,
                                    },
                                );
                            }
                        }
                        Some(Err(err)) => {
                            let status = if cancelled
                                || matches!(err, nanocode::NanocodeError::TurnCancelled)
                            {
                                TurnEndStatus::Cancelled
                            } else {
                                TurnEndStatus::Failed
                            };
                            let error = (status == TurnEndStatus::Failed)
                                .then(|| ProtocolError::new("turn_failed", err.to_string()));
                            let _ = bridge_clone.emit(
                                Some(run_id),
                                WorkerMessage::TurnEnded {
                                    status,
                                    idle: true,
                                    answer: None,
                                    selected_passages: None,
                                    staged_proposal: false,
                                    usage: Some(UsageSummary {
                                        input_tokens: 0,
                                        output_tokens: 0,
                                        model_calls,
                                        tool_calls,
                                    }),
                                    error,
                                },
                            );
                        }
                        None => {
                            let _ = bridge_clone.emit(
                                Some(run_id),
                                WorkerMessage::TurnEnded {
                                    status: TurnEndStatus::Cancelled,
                                    idle,
                                    answer: None,
                                    selected_passages: None,
                                    staged_proposal: false,
                                    usage: Some(UsageSummary {
                                        input_tokens: 0,
                                        output_tokens: 0,
                                        model_calls,
                                        tool_calls,
                                    }),
                                    error: None,
                                },
                            );
                        }
                    }
                    idle
                }));
            }
            HostMessage::ModelResult {
                request_id,
                status,
                content_type,
                body,
                error,
            } => {
                let delivered = bridge.deliver_model_result(
                    &request_id,
                    ModelReply {
                        status,
                        content_type,
                        body,
                        error,
                    },
                );
                if !delivered && !bridge.is_cancelled() && !bridge.is_proposal_staged() {
                    let _ = bridge.emit(
                        frame.run_id.clone(),
                        WorkerMessage::Failed {
                            request_id: Some(request_id),
                            error: ProtocolError::new(
                                "unknown_model_request",
                                "ModelResult did not match an active request.",
                            ),
                            fatal: false,
                        },
                    );
                }
            }
            HostMessage::ToolResult {
                request_id,
                call_id,
                tool_name,
                ok,
                output,
                staged_proposal,
            } => {
                let delivered = bridge.deliver_tool_result(
                    &request_id,
                    ToolReply {
                        call_id,
                        tool_name,
                        ok,
                        output,
                        staged_proposal,
                    },
                );
                if !delivered && !bridge.is_cancelled() && !bridge.is_proposal_staged() {
                    let _ = bridge.emit(
                        frame.run_id.clone(),
                        WorkerMessage::Failed {
                            request_id: Some(request_id),
                            error: ProtocolError::new(
                                "unknown_tool_request",
                                "ToolResult did not match an active request.",
                            ),
                            fatal: false,
                        },
                    );
                }
            }
            HostMessage::Cancel { request_id, .. } => {
                bridge.mark_cancelled();
                let idle = tokio::time::timeout(std::time::Duration::from_secs(2), async {
                    let cancelled = agent.cancel_active_turn().await.is_ok();
                    let joined = match active_task.as_mut() {
                        Some(handle) => matches!(handle.await, Ok(true)),
                        None => true,
                    };
                    active_task = None;
                    cancelled && joined
                })
                .await
                .unwrap_or(false);
                if idle {
                    validator.set_active_run(None);
                }
                let _ = bridge.emit(
                    frame.run_id.clone(),
                    WorkerMessage::CancelAck { request_id, idle },
                );
                if !idle {
                    // Keep a timed-out task attached for shutdown. Never accept another turn.
                    if let Some(handle) = &active_task {
                        handle.abort();
                    }
                    break;
                }
            }
            HostMessage::Close { .. } => {
                bridge.mark_cancelled();
                let _ = tokio::time::timeout(
                    std::time::Duration::from_secs(2),
                    agent.cancel_active_turn(),
                )
                .await;
                if let Some(handle) = active_task.take() {
                    let _ = tokio::time::timeout(std::time::Duration::from_secs(2), handle).await;
                }
                break;
            }
        }
    }

    bridge.mark_cancelled();
    let _ = tokio::time::timeout(
        std::time::Duration::from_secs(2),
        agent.cancel_active_turn(),
    )
    .await;
    if let Some(handle) = active_task.take() {
        let _ = tokio::time::timeout(std::time::Duration::from_secs(2), handle).await;
    }
    event_pump.abort();
    drop(agent);
    let _ = tokio::time::timeout(std::time::Duration::from_secs(2), runtime.shutdown()).await;
    bridge.close_output();
    drop(bridge);
    let _ = tokio::time::timeout(std::time::Duration::from_secs(2), writer_task).await;
    Ok(())
}

#[tokio::main(flavor = "multi_thread", worker_threads = 2)]
async fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().collect();
    let profile = match parse_launch_profile(&args) {
        Ok(p) => p,
        Err(msg) => {
            eprintln!("cloak-agent: {msg}");
            return ExitCode::from(2);
        }
    };
    let stdin = tokio::io::stdin();
    let stdout = tokio::io::stdout();
    match run_worker_session(profile, stdin, stdout).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(msg) => {
            eprintln!("cloak-agent: {msg}");
            ExitCode::from(1)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use agent_protocol::{
        DEFAULT_MAX_TOOL_CALLS_PER_TURN, HostEnvelope, PROTOCOL_VERSION, decode_payload,
    };
    use serde_json::json;
    use tokio::io::{AsyncReadExt, AsyncWriteExt, duplex};

    async fn read_worker_env<R: AsyncRead + Unpin>(r: &mut R) -> WorkerEnvelope {
        let mut len_buf = [0u8; 4];
        r.read_exact(&mut len_buf).await.unwrap();
        let len = u32::from_be_bytes(len_buf) as usize;
        let mut buf = vec![0u8; len];
        r.read_exact(&mut buf).await.unwrap();
        decode_payload(&buf).unwrap()
    }

    async fn write_host_env<W: AsyncWrite + Unpin>(w: &mut W, env: &HostEnvelope) {
        let bytes = agent_protocol::encode_frame(env).unwrap();
        w.write_all(&bytes).await.unwrap();
        w.flush().await.unwrap();
    }

    fn sse_function_call(call_id: &str, name: &str, args_json: &str) -> String {
        let item_id = format!("fc_{call_id}");
        let item = json!({
            "id": item_id,
            "type": "function_call",
            "status": "completed",
            "call_id": call_id,
            "name": name,
            "arguments": args_json
        });
        let resp = json!({
            "id": "resp_1",
            "object": "response",
            "status": "completed",
            "model": WORKER_INTERNAL_MODEL_ID,
            "output": [item],
            "usage": {"input_tokens": 12, "output_tokens": 8, "total_tokens": 20}
        });
        format!(
            "event: response.output_item.done\ndata: {}\n\nevent: response.completed\ndata: {}\n\n",
            json!({"type": "response.output_item.done", "output_index": 0, "item": item}),
            json!({"type": "response.completed", "response": resp})
        )
    }

    fn sse_text_answer(text: &str) -> String {
        let item = json!({
            "id": "msg_1",
            "type": "message",
            "status": "completed",
            "role": "assistant",
            "content": [{"type": "output_text", "text": text, "annotations": []}]
        });
        let resp = json!({
            "id": "resp_2",
            "object": "response",
            "status": "completed",
            "model": WORKER_INTERNAL_MODEL_ID,
            "output": [item],
            "usage": {"input_tokens": 20, "output_tokens": 10, "total_tokens": 30}
        });
        format!(
            "event: response.output_text.delta\ndata: {}\n\nevent: response.output_item.done\ndata: {}\n\nevent: response.completed\ndata: {}\n\n",
            json!({"type": "response.output_text.delta", "delta": text}),
            json!({"type": "response.output_item.done", "output_index": 0, "item": item}),
            json!({"type": "response.completed", "response": resp})
        )
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn full_project_agent_turn_and_staged_proposal_stop_immediately() {
        tokio::time::timeout(std::time::Duration::from_secs(15), async {
        let (mut host_to_worker, worker_in) = duplex(256 * 1024);
        let (worker_out, mut worker_to_host) = duplex(256 * 1024);

        let worker = tokio::spawn(async move {
            run_worker_session(WorkerProfile::ProjectAgent, worker_in, worker_out)
                .await
                .unwrap();
        });

        let mut seq = 0u64;
        let next_seq = |s: &mut u64| {
            *s += 1;
            *s
        };

        write_host_env(
            &mut host_to_worker,
            &HostEnvelope {
                version: PROTOCOL_VERSION,
                session_id: "sess_test".into(),
                run_id: None,
                seq: next_seq(&mut seq),
                body: HostMessage::Hello {
                    request_id: "h1".into(),
                    profile: WorkerProfile::ProjectAgent,
                    model_label: "Mock".into(),
                    max_tool_calls: DEFAULT_MAX_TOOL_CALLS_PER_TURN,
                    instructions_override: None,
                    peer_handoffs_enabled: false,
                },
            },
        )
        .await;

        let ready = read_worker_env(&mut worker_to_host).await;
        assert!(matches!(ready.body, WorkerMessage::Ready { .. }));

        write_host_env(
            &mut host_to_worker,
            &HostEnvelope {
                version: PROTOCOL_VERSION,
                session_id: "sess_test".into(),
                run_id: Some("run_1".into()),
                seq: next_seq(&mut seq),
                body: HostMessage::Turn {
                    request_id: "t1".into(),
                    prompt: "Read README.md and package.json.".into(),
                    context_notes: vec![],
                    passages: None,
                    passage_count: None,
                },
            },
        )
        .await;

        let mut model_round = 0usize;
        let mut saw_read = false;
        let final_status = loop {
            let env = read_worker_env(&mut worker_to_host).await;
            match env.body {
                WorkerMessage::Progress { .. } | WorkerMessage::Answer { .. } => {}
                WorkerMessage::ModelRequest { request_id, .. } => {
                    model_round += 1;
                    let body = if model_round == 1 {
                        sse_function_call("call_1", "read_file", r#"{"path":"README.md"}"#)
                    } else {
                        sse_text_answer("Use `pnpm test` based on README.md and package.json.")
                    };
                    write_host_env(
                        &mut host_to_worker,
                        &HostEnvelope {
                            version: PROTOCOL_VERSION,
                            session_id: "sess_test".into(),
                            run_id: Some("run_1".into()),
                            seq: next_seq(&mut seq),
                            body: HostMessage::ModelResult {
                                request_id,
                                status: 200,
                                content_type: "text/event-stream".into(),
                                body,
                                error: None,
                            },
                        },
                    )
                    .await;
                }
                WorkerMessage::ToolRequest {
                    request_id,
                    call_id,
                    tool_name,
                    arguments,
                } => {
                    assert_eq!(tool_name, "read_file");
                    assert_eq!(arguments["path"], "README.md");
                    saw_read = true;
                    write_host_env(
                        &mut host_to_worker,
                        &HostEnvelope {
                            version: PROTOCOL_VERSION,
                            session_id: "sess_test".into(),
                            run_id: Some("run_1".into()),
                            seq: next_seq(&mut seq),
                            body: HostMessage::ToolResult {
                                request_id,
                                call_id,
                                tool_name,
                                ok: true,
                                output: r#"{"file_ref":"fref_1","path":"README.md","content":"Run the tests with npm test.\n"}"#.into(),
                                staged_proposal: false,
                            },
                        },
                    )
                    .await;
                }
                WorkerMessage::TurnEnded { status, idle, .. } => {
                    assert!(idle);
                    break status;
                }
                other => panic!("Unexpected worker frame: {other:?}"),
            }
        };
        assert!(saw_read);
        assert_eq!(final_status, TurnEndStatus::Completed);

        // Turn 2: staged proposal closes run immediately with NO second model call!
        write_host_env(
            &mut host_to_worker,
            &HostEnvelope {
                version: PROTOCOL_VERSION,
                session_id: "sess_test".into(),
                run_id: Some("run_2".into()),
                seq: next_seq(&mut seq),
                body: HostMessage::Turn {
                    request_id: "t2".into(),
                    prompt: "Propose a fix to README.md.".into(),
                    context_notes: vec![],
                    passages: None,
                    passage_count: None,
                },
            },
        )
        .await;

        let mut turn2_model_calls = 0usize;
        let turn2_status = loop {
            let env = read_worker_env(&mut worker_to_host).await;
            match env.body {
                WorkerMessage::Progress { .. } | WorkerMessage::Answer { .. } => {}
                WorkerMessage::ModelRequest { request_id, .. } => {
                    turn2_model_calls += 1;
                    assert_eq!(
                        turn2_model_calls, 1,
                        "No model call allowed after staged proposal"
                    );
                    let body = sse_function_call(
                        "call_patch",
                        "propose_patch",
                        r#"{"file_ref":"fref_1","base_sha256":"abc","unified_diff":"--- a/README.md\n+++ b/README.md\n@@ -1 +1 @@\n-old\n+new\n"}"#,
                    );
                    write_host_env(
                        &mut host_to_worker,
                        &HostEnvelope {
                            version: PROTOCOL_VERSION,
                            session_id: "sess_test".into(),
                            run_id: Some("run_2".into()),
                            seq: next_seq(&mut seq),
                            body: HostMessage::ModelResult {
                                request_id,
                                status: 200,
                                content_type: "text/event-stream".into(),
                                body,
                                error: None,
                            },
                        },
                    )
                    .await;
                }
                WorkerMessage::ToolRequest {
                    request_id,
                    call_id,
                    tool_name,
                    ..
                } => {
                    assert_eq!(tool_name, "propose_patch");
                    write_host_env(
                        &mut host_to_worker,
                        &HostEnvelope {
                            version: PROTOCOL_VERSION,
                            session_id: "sess_test".into(),
                            run_id: Some("run_2".into()),
                            seq: next_seq(&mut seq),
                            body: HostMessage::ToolResult {
                                request_id,
                                call_id,
                                tool_name,
                                ok: true,
                                output: r#"{"status":"staged_for_review"}"#.into(),
                                staged_proposal: true,
                            },
                        },
                    )
                    .await;
                }
                WorkerMessage::TurnEnded {
                    status,
                    idle,
                    staged_proposal,
                    ..
                } => {
                    assert!(idle);
                    assert!(staged_proposal);
                    break status;
                }
                other => panic!("Unexpected turn2 frame: {other:?}"),
            }
        };
        assert_eq!(turn2_status, TurnEndStatus::StagedProposal);
        assert_eq!(turn2_model_calls, 1);

        write_host_env(
            &mut host_to_worker,
            &HostEnvelope {
                version: PROTOCOL_VERSION,
                session_id: "sess_test".into(),
                run_id: None,
                seq: next_seq(&mut seq),
                body: HostMessage::Close {
                    request_id: "close_1".into(),
                },
            },
        )
        .await;
        worker.await.unwrap();
        })
        .await
        .expect("worker end-to-end test timed out");
    }
}
